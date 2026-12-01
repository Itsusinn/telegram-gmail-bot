mod api;
mod bot;
mod mail;
mod miniapp;
mod setup;
mod summary;
mod sync;
mod telegram;

use api::{Api, setting};
use bot::Bot;
use futures_util::lock::Mutex;
use turingram::types::{ChatType, Update, UpdateKind};
use worker::*;

fn mailbox(env: &Env, chat: &str) -> Result<durable::Stub> {
    env.durable_object("MAILBOX")?.get_by_name(chat)
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    match (req.path().as_str(), req.method()) {
        (path, _) if path.starts_with("/api/mail/") => {
            let response = miniapp::route(req, &env)
                .await
                .or_else(|_| Response::error("Mailbox temporarily unavailable", 502))?;
            let headers = response.headers().clone();
            headers.set("Cache-Control", "no-store")?;
            Ok(response.with_headers(headers))
        }
        ("/health", _) => Response::ok("ok"),
        ("/setup", Method::Post) => {
            let secret = setting(&env, "TELEGRAM_WEBHOOK_SECRET")?;
            let auth = req.headers().get("Authorization")?;
            if auth.as_deref().and_then(|s| s.strip_prefix("Bearer ")) != Some(secret.as_str()) {
                return Response::error("Forbidden", 403);
            }
            mailbox(&env, "telegram-setup")?
                .fetch_with_request(Request::new(
                    "https://mailbox.internal/setup",
                    Method::Post,
                )?)
                .await
        }
        ("/setup", _) => {
            let mut response = Response::error("Use POST", 405)?;
            response.headers_mut().set("Allow", "POST")?;
            Ok(response)
        }
        ("/webhook", Method::Post) => {
            let secret = setting(&env, "TELEGRAM_WEBHOOK_SECRET")?;
            if req
                .headers()
                .get("X-Telegram-Bot-Api-Secret-Token")?
                .as_deref()
                != Some(secret.as_str())
            {
                return Response::error("Forbidden", 403);
            }
            let Ok(update) = req.clone()?.json::<Update>().await else {
                return Response::error("Invalid update", 400);
            };
            if let UpdateKind::Message(message) = &update.kind
                && telegram::message_text(message).is_some_and(|text| text.trim() == "/id")
            {
                if matches!(message.chat.chat_type, ChatType::Private) {
                    // Telegram executes this method when it receives the webhook response.
                    let chat = message.chat.id;
                    return Response::from_json(&serde_json::json!({
                        "method": "sendMessage", "chat_id": chat, "text": chat.to_string()
                    }));
                }
                return Response::ok("ok");
            }
            let Ok(chat) = setting(&env, "TELEGRAM_CHAT_ID") else {
                return Response::ok("ok");
            };
            mailbox(&env, &chat)?.fetch_with_request(req).await
        }
        _ => Response::error("Not found", 404),
    }
}

#[event(scheduled)]
async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    let result = async {
        let response = mailbox(&env, &setting(&env, "TELEGRAM_CHAT_ID")?)?
            .fetch_with_str("https://mailbox.internal/poll")
            .await?;
        if response.status_code() != 200 {
            return Err(Error::RustError("Mailbox sync failed".into()));
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        console_error!("Gmail sync: {}", error);
    }
}

#[durable_object]
pub struct Mailbox {
    api: Api,
    storage: Storage,
    // Durable Object requests can interleave at external fetches. Serialize
    // mailbox operations across these awaits, including the scheduled handler.
    gate: Mutex<()>,
}

impl DurableObject for Mailbox {
    fn new(state: State, env: Env) -> Self {
        Self {
            storage: state.storage(),
            api: Api::new(env),
            gate: Mutex::new(()),
        }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let _lock = self.gate.lock().await;
        if req.path() == "/setup" && req.method() == Method::Post {
            return self.api.setup().await;
        }
        let chat = setting(self.api.env(), "TELEGRAM_CHAT_ID")?
            .parse::<i64>()
            .map_err(|_| Error::RustError("Invalid TELEGRAM_CHAT_ID".into()))?;
        let bot = Bot {
            api: &self.api,
            storage: &self.storage,
            chat,
        };
        match (req.path().as_str(), req.method()) {
            ("/api/mail/list" | "/api/mail/open", Method::Post) => {
                return miniapp::mailbox_request(&self.api, req)
                    .await
                    .or_else(|_| Response::error("Gmail temporarily unavailable", 502));
            }
            ("/poll", Method::Get) => bot.poll().await?,
            ("/webhook", Method::Post) => {
                let Ok(update) = req.json::<Update>().await else {
                    return Response::error("Invalid update", 400);
                };
                let id = i64::from(update.id);
                if !bot.seen(id).await? {
                    if let Err(error) = bot.handle(update).await {
                        console_error!("Telegram update {id}: {error}");
                        bot.say(
                            "The operation could not be confirmed. Check Gmail before retrying.",
                        )
                        .await?;
                    }
                    bot.remember(id).await?;
                }
            }
            _ => return Response::error("Not found", 404),
        }
        Response::ok("ok")
    }
}
