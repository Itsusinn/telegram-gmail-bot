use crate::api::{Api, setting};
use serde::Serialize;
use turingram::{
    client::{Client, Error as ClientError, worker_0_8::Executor},
    methods::Method,
    types::{Message, MessageKind, True},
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
#[serde(tag = "type", rename_all = "lowercase")]
enum MenuButton {
    Commands,
}

#[derive(Serialize)]
struct SetChatMenuButton {
    chat_id: i64,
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

impl Api {
    pub async fn telegram<M: Method + Send>(&self, method: M) -> Result<()> {
        let token = setting(self.env(), "TELEGRAM_BOT_TOKEN")?;
        let client = Client::new(Executor::new(), token.trim());
        client.execute(method).await.map(|_| ()).map_err(|err| {
            // Transport errors may include the request URL, which contains the bot token.
            let message = match err {
                ClientError::Api { error_code, .. } => {
                    format!("Telegram {} returned error {error_code}", M::NAME)
                }
                ClientError::Executor(_) => {
                    format!("Telegram {} request or response failed", M::NAME)
                }
            };
            Error::RustError(message)
        })
    }

    pub async fn configure_menu(&self, chat_id: i64) -> Result<()> {
        self.telegram(SetChatMenuButton {
            chat_id,
            menu_button: MenuButton::Commands,
        })
        .await?;
        let commands = [
            ("list5", "Show latest emails"),
            ("search", "Search Gmail"),
            ("cancel", "Cancel current action"),
            ("start", "Show help"),
            ("id", "Show your private chat ID"),
        ]
        .map(|(command, description)| BotCommand {
            command,
            description,
        });
        self.telegram(SetMyCommands {
            commands: &commands,
        })
        .await
    }
}
