use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use turingram::{
    methods::{AnswerCallbackQuery, EditMessageText, SendMessage},
    types::{InlineKeyboardButton, InlineKeyboardButtonKind, ReplyMarkup, Update, UpdateKind},
};
use worker::{Date, Error, Result, Storage};

use crate::{
    api::Api,
    mail::{Mail, address, clip},
    summary::NotificationText,
};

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
const HELP: &str = "📬 Telegram Gmail Bot\n\n/list5 — latest five emails\n/search <query> — search Gmail\n/cancel — cancel the current action\n/id — show your private chat ID\n/help — show commands\n\nExamples:\n/search from:amazon\n/search subject:invoice\n/search is:unread\n/search has:attachment";

fn button(text: &str, action: &str, id: &str) -> InlineKeyboardButton {
    InlineKeyboardButton {
        text: text.to_owned(),
        kind: InlineKeyboardButtonKind::CallbackData {
            callback_data: format!("{action}:{id}"),
        },
    }
}
fn actions(mail: &Mail, calendar: bool) -> ReplyMarkup {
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
    ReplyMarkup::InlineKeyboard {
        inline_keyboard: rows,
    }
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
        message_id: Option<u32>,
        text: &str,
        reply_markup: Option<ReplyMarkup>,
    ) -> Result<()> {
        let text = clip(text, 4096);
        match message_id {
            Some(message_id) => {
                self.api
                    .edit_message(EditMessageText {
                        chat_id: self.chat,
                        message_id,
                        text,
                        parse_mode: None,
                        entities: None,
                        reply_markup,
                    })
                    .await?;
            }
            None => {
                self.api
                    .telegram(SendMessage {
                        chat_id: self.chat,
                        text,
                        parse_mode: None,
                        entities: None,
                        reply_parameters: None,
                        reply_markup,
                    })
                    .await?;
            }
        }
        Ok(())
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
        let id = i64::from(update.id);
        match update.kind {
            UpdateKind::CallbackQuery(callback) => {
                if let Some(message) = callback.message.filter(|m| m.chat.id == self.chat) {
                    self.api
                        .telegram(AnswerCallbackQuery {
                            callback_query_id: callback.id,
                            text: None,
                            show_alert: false,
                        })
                        .await?;
                    self.callback(id, message.id, callback.data.as_deref().unwrap_or(""))
                        .await?;
                }
            }
            UpdateKind::Message(message) if message.chat.id == self.chat => {
                if let Some(text) = crate::telegram::message_text(&message) {
                    self.command(id, text.trim()).await?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn command(&self, update: i64, text: &str) -> Result<()> {
        let (cmd, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        match cmd {
            "/start" | "/help" => {
                self.api.configure_menu(Some(self.chat)).await?;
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

    async fn page(&self, mut pages: Pages, index: usize, control: Option<u32>) -> Result<()> {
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
            let kb = ReplyMarkup::InlineKeyboard {
                inline_keyboard: vec![buttons],
            };
            self.message(control, &format!("📄 Page {}", index + 1), Some(kb))
                .await?;
        }
        Ok(())
    }

    async fn page_callback(&self, param: &str, control: u32) -> Result<()> {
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

    async fn callback(&self, update: i64, control: u32, data: &str) -> Result<()> {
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
                let body = if action == "show" {
                    mail.full_text(self.api).await?
                } else {
                    mail.text()
                };
                self.message(
                    edit,
                    &format!("{}\n\n{}", heading(&mail), body),
                    Some(actions(&mail, mail.calendar(None, &body).is_some())),
                )
                .await?;
                if action == "show" && mail.has("UNREAD") {
                    self.api.mark_read(id).await?;
                }
                Ok(())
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
                self.message(
                    edit,
                    &prompt,
                    Some(ReplyMarkup::InlineKeyboard {
                        inline_keyboard: vec![keys],
                    }),
                )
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
        let mut notification = NotificationText::new(
            &format!("{}\n\nSummary:\n", heading(mail)),
            &body,
            mail.notification_html().as_deref(),
        );
        if let Some(event) = &event
            && !event.is_empty()
        {
            notification
                .text
                .push_str(&format!("\n\n📅 Calendar invite:\n{event}"));
        }
        self.api
            .notify_with_reader(
                self.chat,
                notification,
                &mail.id,
                actions(mail, event.is_some()),
            )
            .await
    }
}
