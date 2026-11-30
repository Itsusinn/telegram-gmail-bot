use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
};
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use mailparse::{MailAddr, addrparse};
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Part {
    mime_type: String,
    filename: String,
    headers: Vec<Header>,
    body: Body,
    parts: Vec<Part>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Body {
    data: String,
    attachment_id: String,
    size: usize,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReaderPart {
    Html(String),
    Text(String),
}

impl Part {
    fn is_attachment(&self) -> bool {
        !self.filename.is_empty()
            || self
                .header("Content-Disposition")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("attachment")
    }

    fn offers(&self, mime: &str) -> bool {
        !self.is_attachment()
            && (self.mime_type.eq_ignore_ascii_case(mime)
                || (self.mime_type.starts_with("multipart/")
                    && self.parts.iter().any(|p| p.offers(mime))))
    }

    fn reader_parts<'a>(
        &'a self,
        api: &'a crate::api::Api,
        id: &'a str,
        prefer_html: bool,
    ) -> futures_util::future::LocalBoxFuture<'a, worker::Result<Vec<ReaderPart>>> {
        Box::pin(async move {
            if self.is_attachment() {
                return Ok(Vec::new());
            }
            let mime = self.mime_type.to_ascii_lowercase();
            if mime.starts_with("multipart/") {
                let mut parts: Vec<_> = self.parts.iter().collect();
                if mime == "multipart/alternative" {
                    let preferred = if prefer_html {
                        "text/html"
                    } else {
                        "text/plain"
                    };
                    parts.sort_by_key(|p| !p.offers(preferred));
                } else if mime == "multipart/related" {
                    let content_type = mailparse::parse_content_type(self.header("Content-Type"));
                    if let Some(start) = content_type.params.get("start") {
                        parts.sort_by_key(|p| p.header("Content-ID") != start);
                    }
                }
                let mut blocks = Vec::new();
                for part in parts {
                    let contents = part.reader_parts(api, id, prefer_html).await?;
                    if !contents.is_empty() {
                        blocks.extend(contents);
                        if mime == "multipart/alternative" || mime == "multipart/related" {
                            break;
                        }
                    }
                }
                return Ok(blocks);
            }
            if !matches!(mime.as_str(), "text/plain" | "text/html") {
                return Ok(Vec::new());
            }
            let external: Body;
            let data = if self.body.data.is_empty() && !self.body.attachment_id.is_empty() {
                external = api
                    .read(&format!(
                        "messages/{id}/attachments/{}",
                        self.body.attachment_id
                    ))
                    .await?;
                &external.data
            } else {
                &self.body.data
            };
            let bytes = decode_bytes(data)
                .map_err(|_| worker::Error::RustError("Invalid Gmail body encoding".into()))?;
            let content_type = mailparse::parse_content_type(self.header("Content-Type"));
            let charset = content_type
                .params
                .get("charset")
                .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
                .unwrap_or(encoding_rs::UTF_8);
            let (text, _, _) = charset.decode(&bytes);
            if mime == "text/html" && prefer_html && !text.trim().is_empty() {
                return Ok(vec![ReaderPart::Html(text.into_owned())]);
            }
            let text = if mime == "text/html" {
                plain_html(&text)
            } else {
                text.into_owned()
            };
            Ok(if text.trim().is_empty() {
                Vec::new()
            } else {
                vec![ReaderPart::Text(text)]
            })
        })
    }
    fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map_or("", |h| h.value.trim())
    }

    fn collect<'a>(&'a self, parts: &mut Vec<&'a Part>) {
        parts.push(self);
        for part in &self.parts {
            part.collect(parts);
        }
    }

    fn is_calendar(&self) -> bool {
        self.mime_type.eq_ignore_ascii_case("text/calendar")
            || self.filename.to_ascii_lowercase().ends_with(".ics")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mail {
    pub id: String,
    pub thread_id: String,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub snippet: String,
    pub payload: Part,
}

fn decode_bytes(data: &str) -> Result<Vec<u8>, base64::DecodeError> {
    URL_SAFE_NO_PAD
        .decode(data)
        .or_else(|_| URL_SAFE.decode(data))
}

pub fn decode(data: &str) -> String {
    decode_bytes(data)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

// Telegram counts characters after entity parsing. Count UTF-16 units as a conservative bound.
pub fn clip(text: &str, limit: usize) -> String {
    if text.encode_utf16().count() <= limit {
        return text.to_owned();
    }
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        used += c.len_utf16();
        if used >= limit {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

fn plain_html(text: &str) -> String {
    static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)<!--.*?-->|<head\b[^>]*>.*?</head\s*>|<style\b[^>]*>.*?</style\s*>|<script\b[^>]*>.*?</script\s*>").unwrap()
    });
    static BREAKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<(?:br\s*/?|/p|/div|/tr|/li)>").unwrap());
    static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]+>").unwrap());
    let visible = HIDDEN.replace_all(text, "");
    let lines = BREAKS.replace_all(&visible, "\n");
    html_escape::decode_html_entities(&TAGS.replace_all(&lines, ""))
        .trim()
        .to_owned()
}

pub fn address(raw: &str) -> Option<String> {
    if raw.contains(['\r', '\n']) {
        return None;
    }
    let addresses = addrparse(raw).ok()?;
    match &addresses[..] {
        [MailAddr::Single(mail)]
            if mail
                .addr
                .split_once('@')
                .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty()) =>
        {
            Some(mail.addr.clone())
        }
        _ => None,
    }
}

impl Mail {
    pub async fn full_text(&self, api: &crate::api::Api) -> worker::Result<String> {
        let parts = self.payload.reader_parts(api, &self.id, false).await?;
        Ok(parts
            .into_iter()
            .filter_map(|p| match p {
                ReaderPart::Text(text) => Some(text),
                ReaderPart::Html(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    pub async fn reader(
        &self,
        api: &crate::api::Api,
    ) -> worker::Result<(Vec<ReaderPart>, HashMap<String, String>)> {
        let parts = self.payload.reader_parts(api, &self.id, true).await?;
        static CID: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)\bcid:([^\s"'()<>]+)"#).unwrap());
        let mut referenced = HashSet::new();
        for part in &parts {
            if let ReaderPart::Html(html) = part {
                for cap in CID.captures_iter(html) {
                    referenced.insert(
                        percent_encoding::percent_decode_str(&cap[1])
                            .decode_utf8_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        let mut images = HashMap::new();
        let mut remaining = 3 * 1024 * 1024;
        let mut fetched = 0;
        if !referenced.is_empty() {
            for part in self.parts() {
                let cid = part.header("Content-ID").trim_matches(['<', '>']);
                let mime = part.mime_type.to_ascii_lowercase();
                if !referenced.remove(cid)
                    || !matches!(
                        mime.as_str(),
                        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                    )
                {
                    continue;
                }
                let limit = remaining.min(1024 * 1024);
                if part.body.size > limit {
                    continue;
                }
                let external: Body;
                let data = if !part.body.data.is_empty() {
                    &part.body.data
                } else if !part.body.attachment_id.is_empty() && part.body.size > 0 && fetched < 8 {
                    fetched += 1;
                    let path = format!(
                        "messages/{}/attachments/{}",
                        self.id, part.body.attachment_id
                    );
                    let Ok(Some(body)) = api.optional(&path).await else {
                        continue;
                    };
                    external = body;
                    &external.data
                } else {
                    continue;
                };
                if data.len() > limit.div_ceil(3) * 4 {
                    continue;
                }
                if let Ok(bytes) = decode_bytes(data)
                    && bytes.len() <= limit
                {
                    remaining -= bytes.len();
                    images.insert(
                        cid.to_owned(),
                        format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
                    );
                }
            }
        }
        Ok((parts, images))
    }
    pub fn has(&self, label: &str) -> bool {
        self.label_ids.iter().any(|s| s == label)
    }
    pub fn subject(&self) -> &str {
        let subject = self.payload.header("Subject");
        if subject.is_empty() {
            "(no subject)"
        } else {
            subject
        }
    }
    pub fn sender(&self) -> &str {
        self.payload.header("From")
    }
    pub fn recipient(&self) -> Option<String> {
        address(self.payload.header("Reply-To")).or_else(|| address(self.sender()))
    }
    pub fn date(&self) -> String {
        let value = self.payload.header("Date");
        mailparse::dateparse(value)
            .ok()
            .and_then(|s| DateTime::from_timestamp(s, 0))
            .map_or_else(
                || value.to_owned(),
                |d| d.format("%b %d, %Y %H:%M UTC").to_string(),
            )
    }
    fn parts(&self) -> Vec<&Part> {
        let mut parts = Vec::new();
        self.payload.collect(&mut parts);
        parts
    }
    pub fn text(&self) -> String {
        let parts = self.parts();
        for mime in ["text/plain", "text/html"] {
            for part in &parts {
                if !part.mime_type.eq_ignore_ascii_case(mime) || !part.filename.is_empty() {
                    continue;
                }
                let data = decode(&part.body.data);
                let text = if mime == "text/html" {
                    plain_html(&data)
                } else {
                    data
                };
                if !text.trim().is_empty() {
                    return text;
                }
            }
        }
        html_escape::decode_html_entities(&self.snippet).into_owned()
    }
    pub fn calendar_attachment(&self) -> Option<&str> {
        self.parts()
            .into_iter()
            .find(|p| p.is_calendar() && p.body.data.is_empty() && !p.body.attachment_id.is_empty())
            .map(|p| p.body.attachment_id.as_str())
    }
    pub fn calendar(&self, external: Option<&str>, body: &str) -> Option<String> {
        let parts = self.parts();
        let calendar = parts.iter().find(|p| p.is_calendar());
        let inline = calendar.map(|p| decode(&p.body.data)).unwrap_or_default();
        let content = external
            .filter(|s| !s.is_empty())
            .or_else(|| (!inline.is_empty()).then_some(inline.as_str()))
            .unwrap_or(body);
        let lower = body.to_ascii_lowercase();
        if calendar.is_none()
            && !content.contains("BEGIN:VCALENDAR")
            && !["invitation", "calendar", "meeting invite", "rsvp", "event"]
                .iter()
                .any(|k| lower.contains(k))
        {
            return None;
        }
        Some(event_details(content))
    }
    pub fn reply(&self, body: &str) -> Option<String> {
        let to = self.recipient()?;
        let subject = self.subject();
        let subject = if subject.to_ascii_lowercase().starts_with("re:") {
            subject.to_owned()
        } else {
            format!("Re: {subject}")
        };
        let original = self.payload.header("Message-ID");
        let mut headers = Vec::new();
        if !original.is_empty() {
            headers.push(("In-Reply-To", original.to_owned()));
            headers.push((
                "References",
                format!("{} {}", self.payload.header("References"), original)
                    .trim()
                    .to_owned(),
            ));
        }
        Some(mime_message(&to, &subject, body, &headers))
    }
    pub fn forward(&self, to: &str) -> String {
        let text = format!(
            "---------- Forwarded message ----------\r\nFrom: {}\r\nSubject: {}\r\nDate: {}\r\n\r\n{}",
            self.sender(),
            self.subject(),
            self.date(),
            self.text()
        );
        mime_message(to, &format!("Fwd: {}", self.subject()), &text, &[])
    }
}

fn event_details(content: &str) -> String {
    let normalized = content
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "");
    let event = normalized
        .split_once("BEGIN:VEVENT")
        .map(|(_, s)| s.split("END:VEVENT").next().unwrap_or(s))
        .unwrap_or(&normalized);
    let mut details = Vec::new();
    for line in event.lines() {
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let key = key.split(';').next().unwrap_or(key).to_ascii_uppercase();
        let value = value
            .trim()
            .replace("\\n", "\n")
            .replace("\\,", ",")
            .replace("\\;", ";")
            .replace("\\\\", "\\");
        let value = match key.as_str() {
            "SUMMARY" | "EVENT" | "WHAT" | "SUBJECT" => format!("📅 {value}"),
            "DTSTART" => {
                let date =
                    NaiveDateTime::parse_from_str(value.trim_end_matches('Z'), "%Y%m%dT%H%M%S")
                        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                        .or_else(|_| {
                            NaiveDate::parse_from_str(&value, "%Y%m%d").map(|d| d.to_string())
                        })
                        .unwrap_or_else(|_| value.clone());
                format!(
                    "🕐 {date}{}",
                    if value.ends_with('Z') { " UTC" } else { "" }
                )
            }
            "DATE" | "TIME" | "WHEN" => format!("🕐 {value}"),
            "LOCATION" | "WHERE" | "PLACE" => format!("📍 {value}"),
            "ORGANIZER" | "ORGANISED BY" | "FROM" => format!("👤 {value}"),
            "DESCRIPTION" | "DETAILS" | "NOTES" => clip(&value, 200),
            _ => continue,
        };
        details.push(value);
    }
    clip(&details.join("\n"), 700)
}

pub fn summarise(text: &str) -> String {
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

fn mime_message(to: &str, subject: &str, body: &str, extra: &[(&str, String)]) -> String {
    // RFC 2047 encoded words are at most 75 bytes each. Split at UTF-8 boundaries.
    let mut words = Vec::new();
    let mut chunk = String::new();
    for ch in subject.chars().filter(|c| !matches!(c, '\r' | '\n')) {
        if chunk.len() + ch.len_utf8() > 45 {
            words.push(STANDARD.encode(chunk.as_bytes()));
            chunk.clear();
        }
        chunk.push(ch);
    }
    words.push(STANDARD.encode(chunk.as_bytes()));
    let encoded = words
        .iter()
        .map(|w| format!("=?UTF-8?B?{w}?="))
        .collect::<Vec<_>>()
        .join("\r\n ");
    let mut lines = vec![format!("To: {to}"), format!("Subject: {encoded}")];
    for (key, value) in extra {
        lines.push(format!(
            "{key}: {}",
            value.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    }
    lines.push("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n".into());
    let body = STANDARD.encode(body.replace("\r\n", "\n").replace('\n', "\r\n"));
    lines.extend(
        body.as_bytes()
            .chunks(76)
            .map(|chunk| String::from_utf8_lossy(chunk).into_owned()),
    );
    URL_SAFE_NO_PAD.encode(lines.join("\r\n"))
}
