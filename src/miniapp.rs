use crate::api::{Api, setting};
use crate::mail::Mail;
use futures_util::{StreamExt, TryStreamExt, stream};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use std::collections::BTreeMap;
use url::form_urlencoded;
use worker::{Date, Env, Method, Request, Response, Result};

type Signature = Hmac<Sha256>;

fn owner(init: &str, token: &str, chat: i64, now: u64) -> bool {
    if init.len() > 8192 || chat <= 0 {
        return false;
    }
    let mut fields = BTreeMap::new();
    for (key, value) in form_urlencoded::parse(init.as_bytes()) {
        if fields.insert(key, value).is_some() {
            return false;
        }
    }
    let Some(hash) = fields
        .remove("hash")
        .and_then(|s| hex::decode(s.as_bytes()).ok())
    else {
        return false;
    };
    let check = fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut secret = Signature::new_from_slice(b"WebAppData").unwrap();
    secret.update(token.trim().as_bytes());
    let mut mac = Signature::new_from_slice(&secret.finalize().into_bytes()).unwrap();
    mac.update(check.as_bytes());
    if mac.verify_slice(&hash).is_err() {
        return false;
    }
    let date = fields.get("auth_date").and_then(|s| s.parse::<u64>().ok());
    let user = fields
        .get("user")
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    date.is_some_and(|d| d <= now + 30 && now.saturating_sub(d) <= 3600)
        && user.and_then(|u| u["id"].as_i64()) == Some(chat)
}

pub async fn route(req: Request, env: &Env) -> Result<Response> {
    if !matches!(req.path().as_str(), "/api/mail/list" | "/api/mail/open") {
        return Response::error("Not found", 404);
    }
    if req.method() != Method::Post {
        let mut response = Response::error("Use POST", 405)?;
        response.headers_mut().set("Allow", "POST")?;
        return Ok(response);
    }
    let chat = setting(env, "TELEGRAM_CHAT_ID")
        .ok()
        .and_then(|v| v.parse().ok());
    let auth = req.headers().get("Authorization")?;
    let (Some(chat), Some(init)) = (chat, auth.as_deref().and_then(|s| s.strip_prefix("tma ")))
    else {
        return Response::error("Open the mailbox from Telegram", 403);
    };
    if !owner(
        init,
        &setting(env, "TELEGRAM_BOT_TOKEN")?,
        chat,
        Date::now().as_millis() / 1000,
    ) {
        return Response::error("Open the mailbox from Telegram", 403);
    }
    super::mailbox(env, &chat.to_string())?
        .fetch_with_request(req)
        .await
}

fn summary(mail: &Mail) -> Value {
    json!({
        "id": mail.id, "subject": mail.subject(), "sender": mail.sender(), "date": mail.date(),
        "snippet": html_escape::decode_html_entities(&mail.snippet), "unread": mail.has("UNREAD")
    })
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    query: String,
    page: Option<String>,
}

#[derive(Deserialize)]
struct Open {
    id: String,
    #[serde(default)]
    formatted: bool,
}

pub async fn mailbox_request(api: &Api, mut req: Request) -> Result<Response> {
    if req.path() == "/api/mail/open" {
        let Ok(Open { id, formatted }) = req.json().await else {
            return Response::error("Invalid message", 400);
        };
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Response::error("Invalid message", 400);
        }
        let Some(mail) = api.message(&id, false).await? else {
            return Response::error("Message no longer available", 404);
        };
        let mut message =
            json!({"subject": mail.subject(), "sender": mail.sender(), "date": mail.date()});
        if formatted {
            let (parts, images) = mail.reader(api).await?;
            message["parts"] = json!(parts);
            message["images"] = json!(images);
        } else {
            message["body"] = json!(mail.full_text(api).await?);
        }
        if mail.has("UNREAD") {
            api.mark_read(&id).await?;
        }
        return Response::from_json(&message);
    }
    let Ok(Page { query, page }) = req.json().await else {
        return Response::error("Invalid search", 400);
    };
    let query = query.trim();
    if query.len() > 2048 || page.as_ref().is_some_and(|p| p.len() > 2048) {
        return Response::error("Search is too long", 400);
    }
    let result = api
        .listing(
            if query.is_empty() { "in:inbox" } else { query },
            10,
            page.as_deref(),
        )
        .await?;
    let messages: Vec<_> = stream::iter(result.messages)
        .map(|m| async move {
            api.message(&m.id, true)
                .await
                .map(|mail| mail.as_ref().map(summary))
        })
        .buffered(4)
        .try_collect()
        .await?;
    Response::from_json(
        &json!({"messages": messages.into_iter().flatten().collect::<Vec<_>>(), "next": result.next_page_token}),
    )
}
