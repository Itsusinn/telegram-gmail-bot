use crate::mail::clip;
use regex::Regex;
use serde::Serialize;
use std::{collections::HashSet, fmt::Write, sync::LazyLock};
use url::Url;

#[derive(Serialize)]
pub struct NotificationText {
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    entities: Vec<TextLink>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename = "text_link")]
struct TextLink {
    offset: usize,
    length: usize,
    url: String,
}

// Links are atomic during whitespace folding and sentence selection. Reserve
// both delimiters on input so mail text cannot refer to a different destination.
const OPEN: char = '\u{e000}';
const CLOSE: char = '\u{e001}';
type Links = Vec<(String, String)>;

fn link(text: &mut String, links: &mut Links, caption: &str, raw: &str) {
    let caption = caption.split_whitespace().collect::<Vec<_>>().join(" ");
    let url = Url::parse(raw).ok().filter(|u| {
        matches!(u.scheme(), "https" | "http")
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    });
    let Some(url) = url else {
        text.push_str(&caption);
        return;
    };
    let label = if caption.is_empty()
        || Url::parse(&caption).is_ok_and(|u| matches!(u.scheme(), "https" | "http"))
        || caption.starts_with("www.")
    {
        url.host_str().unwrap_or("Link").to_owned()
    } else {
        caption
    };
    write!(text, "{OPEN}{}{CLOSE}", links.len()).unwrap();
    links.push((label, url.to_string()));
}

fn html_node(
    handle: tl::NodeHandle,
    parser: &tl::Parser,
    text: &mut String,
    links: &mut Links,
    depth: usize,
) {
    if depth > 128 {
        return;
    }
    match handle.get(parser) {
        Some(tl::Node::Raw(raw)) => {
            text.push_str(
                &html_escape::decode_html_entities(&raw.as_utf8_str()).replace([OPEN, CLOSE], ""),
            );
        }
        Some(tl::Node::Tag(tag)) => {
            let name = tag.name().as_utf8_str().to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "head" | "script" | "style" | "template" | "noscript"
            ) || tag.attributes().get("hidden").is_some()
            {
                return;
            }
            let block = matches!(
                name.as_str(),
                "p" | "br" | "div" | "tr" | "td" | "li" | "h1" | "h2" | "h3"
            );
            if block {
                text.push('\n');
            }
            let start = text.len();
            for child in tag.children().top().iter() {
                html_node(*child, parser, text, links, depth + 1);
            }
            if name == "a"
                && let Some(Some(href)) = tag.attributes().get("href")
            {
                let label = text.split_off(start);
                link(
                    text,
                    links,
                    &label.replace([OPEN, CLOSE], ""),
                    &html_escape::decode_html_entities(&href.as_utf8_str()),
                );
            }
            if block {
                text.push('\n');
            }
        }
        _ => {}
    }
}

fn label_before_angle(before: &str) -> (&str, &str) {
    // Mail generators put the URL immediately after a short caption, sometimes
    // on the next line. Do not turn the preceding paragraph into a hyperlink.
    let trimmed = before.trim_end();
    if before[trimmed.len()..].matches('\n').count() > 1 {
        return (before, "");
    }
    let caption = trimmed
        .rsplit([
            '\n', '.', '!', '?', '。', '！', '？', '，', ',', ';', '；', ':', '：', CLOSE,
        ])
        .next()
        .unwrap_or("")
        .trim();
    if caption.is_empty() || caption.chars().count() > 48 {
        return (before, "");
    }
    (&before[..trimmed.len() - caption.len()], caption)
}

fn plain_links(source: &str, links: &mut Links) -> String {
    static URLS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?ix)
       \[(?P<label>[^\[\]\r\n\x{e000}\x{e001}]+)\]\(<?(?P<md>https?://(?:[^\s()<>]|\([^\s()<>]*\))+)>?\)
       | <(?P<angle>(?:https?://|www\.)[^\s<>]+(?:\r?\n[\x20\t]*[^\s<>]+)*)>
       | (?P<bare>(?:https?://|\bwww\.)[^\s<>"“”‘’，。！？；：（）【】《》、\x{e000}\x{e001}]+)"#).unwrap()
    });
    let mut output = String::new();
    let mut end = 0;
    for m in URLS.captures_iter(source) {
        let whole = m.get(0).unwrap();
        let before = &source[end..whole.start()];
        let (prefix, label) = if let Some(label) = m.name("label") {
            (before, label.as_str())
        } else if m.name("angle").is_some() {
            label_before_angle(before)
        } else {
            (before, "")
        };
        output.push_str(prefix);
        let raw = m
            .name("md")
            .or(m.name("angle"))
            .or(m.name("bare"))
            .unwrap()
            .as_str();
        let mut dest = raw;
        if m.name("bare").is_some() {
            dest = dest.trim_end_matches(['.', ',', ';', '!', '?', ':']);
            if dest.ends_with(')') && dest.matches(')').count() > dest.matches('(').count() {
                dest = &dest[..dest.len() - 1];
            }
        }
        let mut url: String = dest.split_whitespace().collect();
        if url.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("www.")) {
            url.insert_str(0, "https://");
        }
        link(&mut output, links, label, &url);
        output.push_str(&raw[dest.len()..]);
        end = whole.end();
    }
    output.push_str(&source[end..]);
    output
}

impl NotificationText {
    pub fn new(prefix: &str, plain: &str, html: Option<&str>) -> Self {
        let mut links = Vec::new();
        let mut source = String::new();
        if let Some(dom) = html.and_then(|s| tl::parse(s, Default::default()).ok()) {
            for handle in dom.children() {
                html_node(*handle, dom.parser(), &mut source, &mut links, 0);
            }
        }
        if source.trim().is_empty() || links.is_empty() {
            source = plain.replace([OPEN, CLOSE], "");
            links.clear();
        }
        let selected = summarise(&plain_links(&source, &mut links));
        static TOKEN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\x{e000}(\d+)\x{e001}").unwrap());
        let mut visible = String::new();
        let mut entities = Vec::new();
        let mut units = 0;
        let mut end = 0;
        for m in TOKEN.captures_iter(&selected) {
            let token = m.get(0).unwrap();
            let before = &selected[end..token.start()];
            visible.push_str(before);
            units += before.encode_utf16().count();
            let (label, url) = &links[m[1].parse::<usize>().unwrap()];
            let length = label.encode_utf16().count();
            if units < 2600 && entities.len() < 100 {
                entities.push(TextLink {
                    offset: units,
                    length,
                    url: url.clone(),
                });
            }
            visible.push_str(label);
            units += length;
            end = token.end();
        }
        visible.push_str(&selected[end..]);
        let clipped = clip(&visible, 2600);
        let limit = clipped.encode_utf16().count() - usize::from(clipped != visible);
        let prefix_len = prefix.encode_utf16().count();
        entities.retain_mut(|e| {
            e.length = e.length.min(limit.saturating_sub(e.offset));
            e.offset += prefix_len;
            e.length > 0
        });
        Self {
            text: format!("{prefix}{clipped}"),
            entities,
        }
    }
}

fn summarise(text: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "please",
        "need",
        "request",
        "confirm",
        "deadline",
        "meeting",
        "important",
        "action",
        "update",
        "summary",
        "attachment",
        "schedule",
        "invoice",
        "payment",
        "review",
        "approve",
        "asap",
        "urgent",
        "follow-up",
        "response",
        "required",
    ];
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return "(empty email)".to_owned();
    }
    if clean.split_whitespace().count() <= 300 {
        return clean;
    }
    let sentences: Vec<_> = clean
        .split_inclusive(['.', '!', '?', '。', '！', '？'])
        .collect();
    let mut ranked = Vec::new();
    for (idx, sentence) in sentences.iter().enumerate() {
        let lower = sentence.to_lowercase();
        let words: HashSet<_> = lower.split_whitespace().collect();
        let hits = KEYWORDS.iter().filter(|k| words.contains(**k)).count();
        let middle = idx > sentences.len() * 15 / 100 && idx < sentences.len() * 85 / 100;
        ranked.push((
            hits * 15 + usize::from(middle) * 3 + usize::from(words.len() > 5) * 5,
            idx,
        ));
    }
    ranked.sort_by_key(|&(score, i)| (std::cmp::Reverse(score), i));
    let mut budget = 300;
    let mut picked = Vec::new();
    for (_, i) in ranked {
        let count = sentences[i].split_whitespace().count();
        if count <= budget {
            picked.push(i);
            budget -= count;
        }
    }
    if picked.is_empty() {
        return clean
            .split_whitespace()
            .take(300)
            .collect::<Vec<_>>()
            .join(" ");
    }
    picked.sort_unstable();
    picked
        .iter()
        .map(|&i| sentences[i].trim())
        .collect::<Vec<_>>()
        .join(" ")
}
