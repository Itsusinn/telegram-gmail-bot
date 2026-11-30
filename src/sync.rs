use std::collections::VecDeque;

use crate::{
    api::{Changes, Profile, query},
    bot::Bot,
};
use serde::{Deserialize, Serialize};
use worker::{Date, Result};

const BATCH: usize = 5;

#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    history: String,
    checked_at: u64,
    scan_started: u64,
    page: Option<String>,
    // Payload is saved before delivery. Resume a partially delivered history page
    // before committing its next cursor, including after a Worker restart.
    batch: VecDeque<String>,
    // Older versions checkpointed a delivered notification before marking it read.
    #[serde(rename = "mark_read", skip_serializing_if = "Option::is_none")]
    legacy_delivered: Option<String>,
    next_history: Option<String>,
    next_page: Option<String>,
    recovery_baseline: Option<String>,
}

impl Bot<'_> {
    pub async fn poll(&self) -> Result<()> {
        let stored = self.storage.get::<Cursor>("sync").await?;
        let needs_initial_checkpoint = stored.is_none();
        let mut cursor = match stored {
            Some(existing) => existing,
            None => {
                let kv = self.api.env().kv("EMAIL_BOT_KV")?;
                let legacy = kv.get("gmail_history_id").text().await?;
                let now = Date::now().as_millis() / 1000;
                let baseline = if let Some(history) = legacy.filter(|h| !h.is_empty()) {
                    history
                } else {
                    let profile: Profile = self.api.read("profile").await?;
                    self.storage
                        .put(
                            "sync",
                            Cursor {
                                history: profile.history_id,
                                checked_at: now,
                                ..Default::default()
                            },
                        )
                        .await?;
                    return Ok(());
                };
                Cursor {
                    history: baseline,
                    checked_at: kv
                        .get("last_check_ts")
                        .text()
                        .await?
                        .and_then(|s| s.parse().ok())
                        .unwrap_or_default(),
                    ..Default::default()
                }
            }
        };
        if cursor.batch.is_empty()
            && cursor.legacy_delivered.is_none()
            && cursor.next_history.is_none()
            && cursor.next_page.is_none()
        {
            let advanced = self.load_batch(&mut cursor).await?;
            if !advanced && !needs_initial_checkpoint {
                return Ok(());
            }
            if !cursor.batch.is_empty() {
                self.storage.put("sync", &cursor).await?;
            }
        }

        let sql = self.storage.sql();
        sql.exec("CREATE TABLE IF NOT EXISTS notified (id TEXT PRIMARY KEY, delivered_at INTEGER NOT NULL)", None)?;
        for _ in 0..BATCH {
            let Some(id) = cursor.batch.front() else {
                break;
            };
            let delivered = !sql
                .exec(
                    "SELECT id FROM notified WHERE id = ?",
                    vec![id.as_str().into()],
                )?
                .to_array::<serde_json::Value>()?
                .is_empty();
            let legacy = cursor.legacy_delivered.as_ref() == Some(id);
            if !delivered {
                let mut sent = legacy;
                if !legacy
                    && let Some(mail) = self.api.message(id, false).await?
                    && mail.has("INBOX")
                    && mail.has("UNREAD")
                {
                    self.notify(&mail).await?;
                    sent = true;
                }
                if sent {
                    sql.exec(
                        "INSERT INTO notified VALUES (?, ?)",
                        vec![
                            id.as_str().into(),
                            ((Date::now().as_millis() / 1000) as i64).into(),
                        ],
                    )?;
                }
            }
            cursor.legacy_delivered = None;
            cursor.batch.pop_front();
            self.storage.put("sync", &cursor).await?;
        }
        if cursor.batch.is_empty() {
            cursor.page = cursor.next_page.take();
            if let Some(history) = cursor.next_history.take() {
                cursor.history = history;
                cursor.checked_at = cursor.scan_started;
                // Recovery can overlap the next history scan. Keep receipts across
                // that boundary, including the second shared by both scans.
                sql.exec(
                    "DELETE FROM notified WHERE delivered_at < ?",
                    vec![(cursor.checked_at.saturating_sub(1) as i64).into()],
                )?;
            }
            self.storage.put("sync", &cursor).await?;
        }
        Ok(())
    }

    // False only for an empty history poll at the same, fully committed cursor.
    async fn load_batch(&self, cursor: &mut Cursor) -> Result<bool> {
        if cursor.recovery_baseline.is_none() {
            if cursor.page.is_none() {
                cursor.scan_started = Date::now().as_millis() / 1000;
            }
            let mut args = vec![
                ("startHistoryId", cursor.history.as_str()),
                ("historyTypes", "messageAdded"),
                ("labelId", "INBOX"),
                ("maxResults", "5"),
            ];
            if let Some(page) = &cursor.page {
                args.push(("pageToken", page));
            }
            if let Some(changes) = self
                .api
                .optional::<Changes>(&format!("history?{}", query(&args)))
                .await?
            {
                for record in changes.history {
                    for added in record.messages_added {
                        if !cursor.batch.contains(&added.message.id) {
                            cursor.batch.push_back(added.message.id);
                        }
                    }
                }
                cursor.next_page = changes.next_page_token;
                if cursor.next_page.is_none() {
                    let advanced = !cursor.batch.is_empty()
                        || cursor.page.is_some()
                        || changes.history_id != cursor.history;
                    cursor.next_history = Some(changes.history_id);
                    return Ok(advanced);
                }
                return Ok(true);
            }
            // Google no longer retains this history ID. Snapshot before querying
            // unread mail so arrivals during recovery are covered by the next history scan.
            cursor.recovery_baseline = Some(self.api.read::<Profile>("profile").await?.history_id);
            cursor.page = None;
            // An expired legacy ID without a timestamp cannot distinguish new
            // arrivals from old unread mail. Start fresh instead of marking the backlog read.
            if cursor.checked_at == 0 {
                cursor.next_history = cursor.recovery_baseline.take();
                return Ok(true);
            }
        }
        let search = format!("in:inbox after:{}", cursor.checked_at.saturating_sub(1));
        let listing = self
            .api
            .listing(&search, BATCH, cursor.page.as_deref())
            .await?;
        cursor.next_page = listing.next_page_token;
        cursor
            .batch
            .extend(listing.messages.into_iter().map(|m| m.id));
        if cursor.next_page.is_none() {
            cursor.next_history = cursor.recovery_baseline.take();
        }
        Ok(true)
    }
}
