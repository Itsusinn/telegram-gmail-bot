use crate::mail::Mail;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::cell::RefCell;
use url::form_urlencoded;
use worker::{Date, Env, Error, Fetch, Headers, Method, Request, RequestInit, Response, Result};

pub fn setting(env: &Env, name: &str) -> Result<String> {
    env.secret(name)
        .map(|v| v.to_string())
        .or_else(|_| env.var(name).map(|v| v.to_string()))
        .and_then(|v| {
            if v.is_empty() {
                Err(Error::RustError(format!("Empty setting: {name}")))
            } else {
                Ok(v)
            }
        })
}

async fn request(
    url: &str,
    method: Method,
    bearer: Option<&str>,
    body: Option<(&str, String)>,
) -> Result<Response> {
    let headers = Headers::new();
    let mut init = RequestInit::new();
    init.with_method(method)
        .with_redirect(worker::RequestRedirect::Manual);
    if let Some(token) = bearer {
        headers.set("Authorization", &format!("Bearer {token}"))?;
    }
    if let Some((content_type, body)) = body {
        headers.set("Content-Type", content_type)?;
        init.with_body(Some(body.into()));
    }
    init.with_headers(headers);
    Fetch::Request(Request::new_with_init(url, &init)?)
        .send()
        .await
        .map_err(|_| Error::RustError("Upstream connection failed".into()))
}

fn check(service: &str, response: &Response) -> Result<()> {
    let status = response.status_code();
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(Error::RustError(format!(
            "{service} returned HTTP {status}"
        )))
    }
}

pub fn query(pairs: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs.iter().copied())
        .finish()
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRef {
    pub id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    #[serde(default)]
    pub messages: Vec<MessageRef>,
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub history_id: String,
}

#[derive(Deserialize)]
pub struct Added {
    pub message: MessageRef,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    #[serde(default)]
    pub messages_added: Vec<Added>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    pub history_id: String,
    #[serde(default)]
    pub history: Vec<History>,
    pub next_page_token: Option<String>,
}

pub struct Api {
    env: Env,
    cached_token: RefCell<Option<(String, u64)>>,
}

impl Api {
    pub fn new(env: Env) -> Self {
        Self {
            env,
            cached_token: RefCell::new(None),
        }
    }
    pub fn env(&self) -> &Env {
        &self.env
    }

    async fn access_token(&self) -> Result<String> {
        let now = Date::now().as_millis();
        if let Some((value, expiry)) = &*self.cached_token.borrow()
            && *expiry > now + 60_000
        {
            return Ok(value.clone());
        }
        let form = query(&[
            ("client_id", &setting(&self.env, "GMAIL_CLIENT_ID")?),
            ("client_secret", &setting(&self.env, "GMAIL_CLIENT_SECRET")?),
            ("refresh_token", &setting(&self.env, "GMAIL_REFRESH_TOKEN")?),
            ("grant_type", "refresh_token"),
        ]);
        let mut res = request(
            "https://oauth2.googleapis.com/token",
            Method::Post,
            None,
            Some(("application/x-www-form-urlencoded", form)),
        )
        .await?;
        check("Google OAuth", &res)?;
        let token: Token = res.json().await?;
        self.cached_token.replace(Some((
            token.access_token.clone(),
            now + token.expires_in.saturating_mul(1000),
        )));
        Ok(token.access_token)
    }

    async fn gmail(&self, path: &str, data: Option<Value>) -> Result<Response> {
        let url = format!("https://gmail.googleapis.com/gmail/v1/users/me/{path}");
        for attempt in 0..2 {
            let token = self.access_token().await?;
            let method = if data.is_some() {
                Method::Post
            } else {
                Method::Get
            };
            let body = data.as_ref().map(|v| ("application/json", v.to_string()));
            let res = request(&url, method, Some(&token), body).await?;
            if res.status_code() != 401 || attempt == 1 {
                return Ok(res);
            }
            self.cached_token.replace(None);
        }
        unreachable!()
    }

    pub async fn optional<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>> {
        let mut res = self.gmail(path, None).await?;
        if res.status_code() == 404 {
            return Ok(None);
        }
        check("Gmail", &res)?;
        Ok(Some(res.json().await?))
    }

    pub async fn read<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.optional(path)
            .await?
            .ok_or_else(|| Error::RustError("Gmail resource no longer exists".into()))
    }

    pub async fn message(&self, id: &str, metadata: bool) -> Result<Option<Mail>> {
        let format = if metadata {
            "format=metadata&metadataHeaders=From&metadataHeaders=Subject&metadataHeaders=Date"
        } else {
            "format=full"
        };
        self.optional(&format!("messages/{id}?{format}")).await
    }

    pub async fn listing(&self, search: &str, count: usize, page: Option<&str>) -> Result<Listing> {
        let count = count.to_string();
        let mut parts = vec![("maxResults", count.as_str()), ("q", search)];
        if let Some(token) = page {
            parts.push(("pageToken", token));
        }
        self.read(&format!("messages?{}", query(&parts))).await
    }

    pub async fn write(&self, path: &str, data: Value) -> Result<()> {
        let res = self.gmail(path, Some(data)).await?;
        check("Gmail", &res)
    }

    pub async fn label(&self, id: &str, label: &str, add: bool) -> Result<()> {
        let key = if add { "addLabelIds" } else { "removeLabelIds" };
        self.write(&format!("messages/{id}/modify"), json!({(key):[label]}))
            .await
    }

    pub async fn mark_read(&self, id: &str) -> Result<()> {
        let response = self
            .gmail(
                &format!("messages/{id}/modify"),
                Some(json!({"removeLabelIds":["UNREAD"]})),
            )
            .await?;
        if response.status_code() == 404 {
            return Ok(());
        }
        check("Gmail", &response)
    }

    pub async fn telegram(&self, method: &str, data: Value) -> Result<()> {
        let url = format!(
            "https://api.telegram.org/bot{}/{method}",
            setting(&self.env, "TELEGRAM_BOT_TOKEN")?
        );
        let mut res = request(
            &url,
            Method::Post,
            None,
            Some(("application/json", data.to_string())),
        )
        .await?;
        check("Telegram", &res)?;
        #[derive(Deserialize)]
        struct Outcome {
            ok: bool,
        }
        if res.json::<Outcome>().await?.ok {
            Ok(())
        } else {
            Err(Error::RustError(format!("Telegram rejected {method}")))
        }
    }
}
