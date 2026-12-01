use crate::api::{Api, setting};
use crate::summary::NotificationText;
use serde::Serialize;
use turingram::{
    client::{Client, Error as ClientError, worker_0_8::Executor},
    methods::{EditMessageText, Method},
    types::{Message, MessageKind, ReplyMarkup, True},
};
use worker::{Error, Result};

pub fn message_text(message: &Message) -> Option<&str> {
    match &message.kind {
        MessageKind::Text { text, .. } => Some(text),
        // Telegram can introduce formatting entities the library doesn't model yet.
        MessageKind::Other(raw) => raw.get("text")?.as_str(),
    }
}

// turingram provides message and callback methods; the menu methods use its extension API.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum MenuButton {
    Commands,
    WebApp { text: &'static str, web_app: WebApp },
}

#[derive(Serialize)]
struct WebApp {
    url: String,
}

// The pinned turingram keyboard type only supports callback_data and url.
#[derive(Serialize)]
struct Notification {
    chat_id: i64,
    #[serde(flatten)]
    message: NotificationText,
    link_preview_options: serde_json::Value,
    reply_markup: serde_json::Value,
}

impl Method for Notification {
    type Response = Message;
    const NAME: &str = "sendMessage";
}

#[derive(Serialize)]
struct SetChatMenuButton {
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_id: Option<i64>,
    menu_button: MenuButton,
}

impl Method for SetChatMenuButton {
    type Response = True;
    const NAME: &str = "setChatMenuButton";
}

#[derive(Serialize)]
struct BotCommand {
    command: &'static str,
    description: &'static str,
}

#[derive(Serialize)]
struct SetMyCommands<'a> {
    commands: &'a [BotCommand],
}

impl Method for SetMyCommands<'_> {
    type Response = True;
    const NAME: &str = "setMyCommands";
}

// Transport errors may include the request URL, which contains the bot token.
fn telegram_error<T>(method: &str, error: ClientError<T>) -> Error {
    Error::RustError(match error {
        ClientError::Api { error_code, .. } => {
            format!("Telegram {method} returned error {error_code}")
        }
        ClientError::Executor(_) => format!("Telegram {method} request or response failed"),
    })
}

impl Api {
    fn reader_url(&self, message: Option<&str>) -> Result<String> {
        let mut url =
            url::Url::parse(&setting(self.env(), "TELEGRAM_WEBHOOK_URL")?)?.join("/app")?;
        if let Some(id) = message {
            url.query_pairs_mut().append_pair("message", id);
        }
        Ok(url.to_string())
    }

    pub async fn notify_with_reader(
        &self,
        chat_id: i64,
        message: NotificationText,
        id: &str,
        actions: ReplyMarkup,
    ) -> Result<()> {
        let ReplyMarkup::InlineKeyboard { inline_keyboard } = actions;
        let mut rows = vec![
            serde_json::json!([{"text": "Read full message", "web_app": {"url": self.reader_url(Some(id))?}}]),
        ];
        for row in inline_keyboard {
            rows.push(serde_json::to_value(row)?);
        }
        self.telegram(Notification {
            chat_id,
            message,
            link_preview_options: serde_json::json!({"is_disabled": true}),
            reply_markup: serde_json::json!({"inline_keyboard": rows}),
        })
        .await?;
        Ok(())
    }
    fn telegram_client(&self) -> Result<Client<Executor>> {
        let token = setting(self.env(), "TELEGRAM_BOT_TOKEN")?;
        Ok(Client::new(Executor::new(), token.trim()))
    }

    pub async fn telegram<M: Method + Send>(&self, method: M) -> Result<M::Response> {
        self.telegram_client()?
            .execute(method)
            .await
            .map_err(|e| telegram_error(M::NAME, e))
    }

    pub async fn edit_message(&self, edit: EditMessageText) -> Result<()> {
        match self.telegram_client()?.execute(edit).await {
            Ok(_) => Ok(()),
            // On retry the body can already be visible while Gmail is still unread.
            Err(ClientError::Api {
                error_code: 400,
                description,
            }) if description.contains("message is not modified") => Ok(()),
            Err(error) => Err(telegram_error(EditMessageText::NAME, error)),
        }
    }

    pub async fn configure_menu(&self, chat_id: Option<i64>) -> Result<()> {
        let chat_id = chat_id
            .or_else(|| setting(self.env(), "TELEGRAM_CHAT_ID").ok()?.parse().ok())
            .filter(|id| *id > 0);
        self.telegram(SetChatMenuButton {
            chat_id,
            menu_button: if chat_id.is_some() {
                MenuButton::WebApp {
                    text: "Inbox",
                    web_app: WebApp {
                        url: self.reader_url(None)?,
                    },
                }
            } else {
                MenuButton::Commands
            },
        })
        .await?;
        let commands = [
            ("list5", "Show latest emails"),
            ("search", "Search Gmail"),
            ("cancel", "Cancel current action"),
            ("start", "Show help"),
            ("id", "Show your private chat ID"),
            ("help", "Show available commands"),
        ]
        .map(|(command, description)| BotCommand {
            command,
            description,
        });
        self.telegram(SetMyCommands {
            commands: &commands,
        })
        .await?;
        Ok(())
    }
}
