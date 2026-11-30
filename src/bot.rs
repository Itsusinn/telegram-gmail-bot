use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use worker::{Date, Error, Result, Storage};

use crate::{
    api::Api,
    mail::{Mail, address, clip, summarise},
};

#[derive(Deserialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
    pub callback_query: Option<Callback>,
}
#[derive(Deserialize)]
pub struct Message {
    message_id: i64,
    chat: Chat,
    text: Option<String>,
}
#[derive(Deserialize)]
struct Chat {
    id: i64,
}
#[derive(Deserialize)]
pub struct Callback {
    id: String,
    message: Option<Message>,
    data: Option<String>,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Action {
    ReplyBody,
    ForwardEmail,
    DeleteConfirm,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Conversation {
    action: Action,
    msg_id: String,
    timestamp: u64,
}
#[derive(Deserialize, Serialize)]
struct Pages {
    session: i64,
    query: String,
    count: usize,
    tokens: Vec<Option<String>>,
    expires: u64,
}

const TEN_MINUTES: u64 = 600_000;
const HELP: &str = "📬 Telegram Gmail Bot\n\n/list5 — latest five emails\n/search <query> — search Gmail\n/cancel — cancel the current action\n/help — show commands\n\nExamples:\n/search from:amazon\n/search subject:invoice\n/search is:unread\n/search has:attachment";

fn button(text: &str, action: &str, id: &str) -> Value {
    json!({"text":text, "callback_data":format!("{action}:{id}")})
}
fn actions(mail: &Mail, calendar: bool) -> Value {
    let id = &mail.id;
    let mut rows = vec![
        vec![
            button("👁 Show", "show", id),
            button("📩 Reply", "reply", id),
        ],
        vec![
            button("↪️ Forward", "forward", id),
            button(
                if mail.has("IMPORTANT") {
                    "❗ Important"
                } else {
                    "❕ Mark important"
                },
                "important",
                id,
            ),
        ],
        vec![
            button(
                if mail.has("STARRED") {
                    "⭐ Starred"
                } else {
                    "☆ Star"
                },
                "star",
                id,
            ),
            button("🗑 Delete", "delete", id),
        ],
    ];
    if calendar {
        rows.push(vec![
            button("✅ Accept", "cal_accept", id),
            button("❌ Decline", "cal_decline", id),
        ]);
    }
    json!({"inline_keyboard":rows})
}

fn heading(mail: &Mail) -> String {
    let flags = format!(
        "{}{}",
        if mail.has("STARRED") { " ⭐" } else { "" },
        if mail.has("IMPORTANT") { " ❗" } else { "" }
    );
    format!(
        "📧 {}{flags}\n👤 {}\n🕐 {}",
        clip(mail.subject(), 180),
        clip(mail.sender(), 200),
        clip(&mail.date(), 70)
    )
}

pub struct Bot<'a> {
    pub api: &'a Api,
    pub storage: &'a Storage,
    pub chat: i64,
}

impl Bot<'_> {
    async fn message(
        &self,
        message_id: Option<i64>,
        text: &str,
        keyboard: Option<Value>,
    ) -> Result<()> {
        let mut body = json!({"chat_id":self.chat, "text":clip(text,4096)});
        let method = match message_id {
            Some(id) => {
                body["message_id"] = json!(id);
                "editMessageText"
            }
            None => "sendMessage",
        };
        if let Some(keyboard) = keyboard {
            body["reply_markup"] = keyboard;
        }
        self.api.telegram(method, body).await
    }

    pub async fn say(&self, text: &str) -> Result<()> {
        self.message(None, text, None).await
    }

    async fn conversation(&self) -> Result<Option<Conversation>> {
        // Import a pending TypeScript conversation on first access. A cleared state
        // is persisted as null so delayed KV propagation cannot resurrect it.
        let state = match self.storage.get::<String>("conversation").await? {
            Some(raw) => serde_json::from_str::<Option<Conversation>>(&raw)?,
            None => {
                let state = self
                    .api
                    .env()
                    .kv("EMAIL_BOT_KV")?
                    .get(&format!("conv_{}", self.chat))
                    .json()
                    .await?;
                self.save_conversation(&state).await?;
                state
            }
        };
        Ok(state.filter(|c| Date::now().as_millis().saturating_sub(c.timestamp) < TEN_MINUTES))
    }
    async fn save_conversation(&self, state: &Option<Conversation>) -> Result<()> {
        self.storage
            .put("conversation", serde_json::to_string(state)?)
            .await
    }

    pub async fn seen(&self, update: i64) -> Result<bool> {
        let ids: Vec<i64> = self.storage.get("updates").await?.unwrap_or_default();
        Ok(ids.contains(&update))
    }
    pub async fn remember(&self, update: i64) -> Result<()> {
        let mut ids: Vec<i64> = self.storage.get("updates").await?.unwrap_or_default();
        if !ids.contains(&update) {
            if ids.len() >= 256 {
                ids.remove(0);
            }
            ids.push(update);
            self.storage.put("updates", ids).await?;
        }
        Ok(())
    }

    pub async fn handle(&self, update: Update) -> Result<()> {
        if let Some(callback) = update.callback_query {
            if let Some(message) = callback.message.filter(|m| m.chat.id == self.chat) {
                self.api
                    .telegram(
                        "answerCallbackQuery",
                        json!({"callback_query_id":callback.id}),
                    )
                    .await?;
                self.callback(
                    update.update_id,
                    message.message_id,
                    callback.data.as_deref().unwrap_or(""),
                )
                .await?;
            }
        } else if let Some(message) = update.message.filter(|m| m.chat.id == self.chat)
            && let Some(text) = message.text
        {
            self.command(update.update_id, text.trim()).await?;
        }
        Ok(())
    }

    async fn command(&self, update: i64, text: &str) -> Result<()> {
        let (cmd, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        match cmd {
            "/start" | "/help" => {
                self.api
                    .telegram(
                        "setChatMenuButton",
                        json!({"chat_id":self.chat,"menu_button":{"type":"commands"}}),
                    )
                    .await?;
                let commands = [
                    ("list5", "Show latest emails"),
                    ("search", "Search Gmail"),
                    ("cancel", "Cancel current action"),
                    ("start", "Show help"),
                ];
                self.api.telegram("setMyCommands",json!({"commands":commands.map(|(a,b)|json!({"command":a,"description":b}))})).await?;
                self.say(HELP).await
            }
            "/cancel" => {
                self.save_conversation(&None).await?;
                self.say("Cancelled.").await
            }
            "/list5" | "/search" => {
                let search = cmd == "/search";
                if search && arg.trim().is_empty() {
                    return self.say("Usage: /search <query>\nExamples: /search from:amazon or /search is:unread").await;
                }
                let pages = Pages {
                    session: update,
                    query: if search {
                        arg.trim().to_owned()
                    } else {
                        String::new()
                    },
                    count: if search { 10 } else { 5 },
                    tokens: vec![None],
                    expires: 0,
                };
                self.page(pages, 0, None).await
            }
            _ if !text.starts_with('/') && !text.is_empty() => {
                if let Some(state) = self.conversation().await? {
                    return self.input(update, state, text).await;
                }
                self.say("Unknown command. Try /help.").await
            }
            _ => self.say("Unknown command. Try /help.").await,
        }
    }

    async fn input(&self, update: i64, state: Conversation, text: &str) -> Result<()> {
        let recipient = if state.action == Action::ForwardEmail {
            let Some(to) = address(text) else {
                return self
                    .say("Invalid recipient. Enter one email address or /cancel.")
                    .await;
            };
            Some(to)
        } else {
            None
        };
        if state.action == Action::DeleteConfirm {
            return self.say("Use the confirmation buttons or /cancel.").await;
        }
        let Some(mail) = self.api.message(&state.msg_id, false).await? else {
            return self.say("Email no longer available.").await;
        };
        let (data, notice) = match recipient {
            Some(to) => (
                json!({"raw":mail.forward(&to)}),
                format!("✅ Forwarded to {to}"),
            ),
            None => {
                let Some(raw) = mail.reply(text) else {
                    return self.say("No valid reply address.").await;
                };
                (
                    json!({"raw":raw, "threadId":mail.thread_id}),
                    format!("✅ Reply sent to {}", mail.recipient().unwrap_or_default()),
                )
            }
        };
        // Gmail send has no idempotency key. Never replay it automatically if
        // the upstream accepted the message but its response was lost.
        self.remember(update).await?;
        self.save_conversation(&None).await?;
        self.api.write("messages/send", data).await?;
        self.say(&notice).await
    }

    async fn page(&self, mut pages: Pages, index: usize, control: Option<i64>) -> Result<()> {
        let listing = self
            .api
            .listing(&pages.query, pages.count, pages.tokens[index].as_deref())
            .await?;
        for (i, m) in listing.messages.iter().enumerate() {
            if let Some(mail) = self.api.message(&m.id, true).await? {
                self.message(
                    None,
                    &format!("{}. {}", index * pages.count + i + 1, heading(&mail)),
                    Some(actions(&mail, false)),
                )
                .await?;
            }
        }
        pages.tokens.truncate(index + 1);
        let mut buttons = Vec::new();
        if index > 0 {
            buttons.push(button(
                "⬅️ Prev",
                "page",
                &format!("{}:{}", pages.session, index - 1),
            ));
        }
        if let Some(token) = listing.next_page_token {
            pages.tokens.push(Some(token));
            buttons.push(button(
                "Next ➡️",
                "page",
                &format!("{}:{}", pages.session, index + 1),
            ));
        }
        pages.expires = Date::now().as_millis() + TEN_MINUTES;
        self.storage.put("pages", &pages).await?;
        if listing.messages.is_empty() {
            return self.message(control, "📭 No emails found.", None).await;
        }
        if control.is_some() || !buttons.is_empty() {
            let kb = json!({"inline_keyboard":[buttons]});
            self.message(control, &format!("📄 Page {}", index + 1), Some(kb))
                .await?;
        }
        Ok(())
    }

    async fn page_callback(&self, param: &str, control: i64) -> Result<()> {
        let pages: Option<Pages> = self.storage.get("pages").await?;
        if let Some(pages) = pages
            && let Some((session, index)) = param.split_once(':')
            && session.parse::<i64>().ok() == Some(pages.session)
            && let Ok(i) = index.parse::<usize>()
            && i < pages.tokens.len()
            && pages.expires > Date::now().as_millis()
        {
            return self.page(pages, i, Some(control)).await;
        }
        self.message(Some(control), "Page expired. Use /list5 or /search.", None)
            .await
    }

    async fn callback(&self, update: i64, control: i64, data: &str) -> Result<()> {
        let Some((action, id)) = data.split_once(':') else {
            return Ok(());
        };
        if action == "page" {
            return self.page_callback(id, control).await;
        }
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Ok(());
        }
        if action == "confirm_delete" || action == "cancel_delete" {
            let pending = self.conversation().await?;
            if !pending.is_some_and(|c| c.action == Action::DeleteConfirm && c.msg_id == id) {
                return self
                    .message(Some(control), "This deletion request expired.", None)
                    .await;
            }
        }
        let edit = Some(control);
        if action == "confirm_delete" {
            self.remember(update).await?;
            self.api
                .write(&format!("messages/{id}/trash"), json!({}))
                .await?;
            self.save_conversation(&None).await?;
            return self.message(edit, "🗑️ Moved to trash.", None).await;
        }
        let Some(mail) = self.api.message(id, false).await? else {
            return self.message(edit, "Email no longer available.", None).await;
        };
        match action {
            "show" | "cancel_action" | "cancel_delete" => {
                if action.starts_with("cancel") {
                    self.save_conversation(&None).await?;
                }
                let body = mail.text();
                self.message(
                    edit,
                    &format!("{}\n\n{}", heading(&mail), body),
                    Some(actions(&mail, mail.calendar(None, &body).is_some())),
                )
                .await
            }
            "reply" | "forward" | "delete" => {
                let (kind, prompt, keys) = match action {
                    "reply" => (
                        Action::ReplyBody,
                        format!(
                            "Replying to {}\nType your reply:",
                            mail.recipient().unwrap_or_default()
                        ),
                        vec![button("❌ Cancel", "cancel_action", id)],
                    ),
                    "forward" => (
                        Action::ForwardEmail,
                        "Enter recipient email address:".into(),
                        vec![button("❌ Cancel", "cancel_action", id)],
                    ),
                    _ => (
                        Action::DeleteConfirm,
                        "Move this email to trash?".into(),
                        vec![
                            button("Yes, delete", "confirm_delete", id),
                            button("Cancel", "cancel_delete", id),
                        ],
                    ),
                };
                self.save_conversation(&Some(Conversation {
                    action: kind,
                    msg_id: id.to_owned(),
                    timestamp: Date::now().as_millis(),
                }))
                .await?;
                self.message(edit, &prompt, Some(json!({"inline_keyboard":[keys]})))
                    .await
            }
            "star" | "important" => {
                let (label, on, off) = if action == "star" {
                    ("STARRED", "⭐ Starred", "☆ Unstarred")
                } else {
                    ("IMPORTANT", "❗ Marked important", "Unmarked important")
                };
                let add = !mail.has(label);
                self.remember(update).await?;
                self.api.label(id, label, add).await?;
                self.message(edit, if add { on } else { off }, None).await
            }
            "cal_accept" | "cal_decline" => {
                let accept = action == "cal_accept";
                let reply = if accept {
                    "Thank you for the invitation. I accept."
                } else {
                    "Thank you for the invitation. I am unable to attend."
                };
                let raw = mail
                    .reply(reply)
                    .ok_or_else(|| Error::RustError("Invite has no reply address".into()))?;
                self.remember(update).await?;
                self.api
                    .write(
                        "messages/send",
                        json!({"raw":raw,"threadId":mail.thread_id}),
                    )
                    .await?;
                self.message(
                    edit,
                    if accept {
                        "✅ RSVP acceptance sent"
                    } else {
                        "RSVP decline sent"
                    },
                    None,
                )
                .await
            }
            _ => Ok(()),
        }
    }

    pub async fn notify(&self, mail: &Mail) -> Result<()> {
        let body = mail.text();
        let external = if let Some(attachment) = mail.calendar_attachment() {
            let path = format!("messages/{}/attachments/{attachment}", mail.id);
            let data: Option<Value> = self.api.optional(&path).await?;
            data.and_then(|v| v["data"].as_str().map(crate::mail::decode))
        } else {
            None
        };
        let event = mail.calendar(external.as_deref(), &body);
        let mut text = format!(
            "{}\n\nSummary:\n{}",
            heading(mail),
            clip(&summarise(&body), 2600)
        );
        if let Some(event) = &event
            && !event.is_empty()
        {
            text.push_str(&format!("\n\n📅 Calendar invite:\n{event}"));
        }
        self.message(None, &text, Some(actions(mail, event.is_some())))
            .await
    }
}
