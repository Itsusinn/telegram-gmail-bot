use crate::api::{Api, setting};
use serde::{Deserialize, Serialize};
use serde_json::json;
use turingram::{
    methods::Method,
    types::{True, User},
};
use url::Url;
use web_sys::{Blob, BlobPropertyBag, FormData};
use worker::{Error, Fetch, Request, RequestInit, RequestRedirect, Response, Result, js_sys};

#[derive(Serialize)]
struct SetWebhook<'a> {
    url: &'a str,
    secret_token: &'a str,
    allowed_updates: [&'static str; 2],
}

impl Method for SetWebhook<'_> {
    type Response = True;
    const NAME: &str = "setWebhook";
}

#[derive(Serialize)]
struct GetMe {}

impl Method for GetMe {
    type Response = User;
    const NAME: &str = "getMe";
}

#[derive(Serialize)]
struct GetUserProfilePhotos {
    user_id: i64,
    limit: u8,
}

#[derive(Deserialize)]
struct ProfilePhotos {
    total_count: u32,
}

impl Method for GetUserProfilePhotos {
    type Response = ProfilePhotos;
    const NAME: &str = "getUserProfilePhotos";
}

impl Api {
    pub async fn setup(&self) -> Result<Response> {
        let url = setting(self.env(), "TELEGRAM_WEBHOOK_URL")?;
        let Ok(url) = Url::parse(&url) else {
            return Response::error("Invalid TELEGRAM_WEBHOOK_URL", 500);
        };
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/webhook"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Response::error("Expected an HTTPS webhook URL ending in /webhook", 500);
        }
        let secret = setting(self.env(), "TELEGRAM_WEBHOOK_SECRET")?;
        let webhook = self
            .telegram(SetWebhook {
                url: url.as_str(),
                secret_token: &secret,
                allowed_updates: ["message", "callback_query"],
            })
            .await
            .map(|_| "configured");
        let commands = self.configure_menu(None).await.map(|_| "configured");
        let avatar = self.ensure_avatar().await;
        let ok = webhook.is_ok() && commands.is_ok() && avatar.is_ok();
        let status = |result: Result<&str>| match result {
            Ok(value) => value.to_owned(),
            Err(error) => error.to_string(),
        };
        Ok(Response::from_json(&json!({
            "ok": ok, "webhook": status(webhook), "commands": status(commands), "avatar": status(avatar)
        }))?.with_status(if ok { 200 } else { 502 }))
    }

    async fn ensure_avatar(&self) -> Result<&'static str> {
        let bot = self.telegram(GetMe {}).await?;
        let photos = self
            .telegram(GetUserProfilePhotos {
                user_id: bot.id,
                limit: 1,
            })
            .await?;
        if photos.total_count > 0 {
            return Ok("already_set");
        }

        // turingram's Worker executor sends JSON; Telegram requires a fresh multipart upload here.
        let jpeg = js_sys::Uint8Array::from(include_bytes!("bot-avatar.jpg").as_slice());
        let options = BlobPropertyBag::new();
        options.set_type("image/jpeg");
        let blob =
            Blob::new_with_u8_array_sequence_and_options(&js_sys::Array::of1(&jpeg), &options)?;
        let form = FormData::new()?;
        form.append_with_str("photo", r#"{"type":"static","photo":"attach://avatar"}"#)?;
        form.append_with_blob_and_filename("avatar", &blob, "avatar.jpg")?;
        let token = setting(self.env(), "TELEGRAM_BOT_TOKEN")?;
        let mut init = RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_redirect(RequestRedirect::Manual)
            .with_body(Some(form.into()));
        let url = format!(
            "https://api.telegram.org/bot{}/setMyProfilePhoto",
            token.trim()
        );
        let transport_error =
            |_| Error::RustError("Telegram setMyProfilePhoto request failed".into());
        let request = Request::new_with_init(&url, &init).map_err(transport_error)?;
        let mut response = Fetch::Request(request)
            .send()
            .await
            .map_err(transport_error)?;
        let http_status = response.status_code();
        #[derive(Deserialize)]
        struct UploadResponse {
            ok: bool,
            result: Option<True>,
            error_code: Option<u16>,
        }
        let reply: UploadResponse = response.json().await.map_err(|_| {
            Error::RustError(format!(
                "Telegram setMyProfilePhoto returned an invalid response (HTTP {http_status})"
            ))
        })?;
        if http_status != 200 || !reply.ok || reply.result.is_none() {
            return Err(Error::RustError(format!(
                "Telegram setMyProfilePhoto returned error {}",
                reply.error_code.unwrap_or(http_status)
            )));
        }
        Ok("uploaded")
    }
}
