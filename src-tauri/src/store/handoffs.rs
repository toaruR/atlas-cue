use std::collections::HashMap;

use chrono::Utc;
use lens_core::redact::{sanitize, Field};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::{current_snapshot, db_error, visible_project, Result, Store};
use crate::snapshot::{Snapshot, Timestamp};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    author: String,
    summary: String,
    verification: Option<String>,
    blocker: Option<String>,
    next_step: Option<String>,
    question: Option<String>,
    reply_to: Option<i64>,
}

impl Entry {
    fn validate(&mut self) -> Result<()> {
        fn clean(text: &mut String, limit: usize) -> Result<()> {
            if text.trim().is_empty() || text.chars().count() > limit {
                return Err(format!(
                    "引き継ぎの各項目は空白を避け、1〜{limit}文字で入力してください。"
                ));
            }
            *text = sanitize(text.trim(), Field::Text);
            Ok(())
        }
        clean(&mut self.author, 80)?;
        clean(&mut self.summary, 1200)?;
        for text in [
            &mut self.verification,
            &mut self.blocker,
            &mut self.next_step,
            &mut self.question,
        ]
        .into_iter()
        .flatten()
        {
            clean(text, 600)?;
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub id: i64,
    pub created_at: Timestamp,
    #[serde(flatten)]
    pub entry: Entry,
}

impl Handoff {
    pub fn preview(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id, "createdAt": self.created_at, "author": self.entry.author,
            "summary": lens_core::redact::truncate_chars(&self.entry.summary, 200),
            "verification": self.entry.verification.as_deref().map(|s| lens_core::redact::truncate_chars(s, 120)),
            "nextStep": self.entry.next_step.as_deref().map(|s| lens_core::redact::truncate_chars(s, 120)),
            "blocker": self.entry.blocker.as_deref().map(|s| lens_core::redact::truncate_chars(s, 120)),
            "question": self.entry.question.as_deref().map(|s| lens_core::redact::truncate_chars(s, 120)),
            "replyTo": self.entry.reply_to,
        })
    }
}

impl Store {
    pub fn append_handoff(&self, id: &str, expected: i64, mut entry: Entry) -> Result<Handoff> {
        entry.validate()?;
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let project = visible_project(&tx, id)?;
        if project.updated_at != expected {
            return Err("プロジェクトが更新されました。最新の内容を確認してください。".into());
        }
        let path = project.details.path;
        if let Some(parent) = entry.reply_to {
            let exists: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM project_handoffs WHERE project_id = ?1 AND path = ?2 AND id = ?3)",
                params![id, path, parent], |row| row.get(0),
            ).map_err(db_error)?;
            if !exists {
                return Err("このプロジェクトに返信先が見つかりません。".into());
            }
        }
        let now = Utc::now().timestamp_millis();
        tx.execute(
            "INSERT INTO project_handoffs
             (project_id, path, created_at, author, summary, verification, blocker, next_step, question, reply_to)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![id, path, now, entry.author, entry.summary, entry.verification, entry.blocker,
                    entry.next_step, entry.question, entry.reply_to],
        ).map_err(db_error)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(db_error)?;
        Ok(Handoff {
            id,
            created_at: Timestamp(now),
            entry,
        })
    }

    pub fn handoffs(
        &self,
        id: &str,
        before_id: Option<i64>,
        limit: usize,
    ) -> Result<(i64, Vec<Handoff>)> {
        let mut conn = self.connection()?;
        let tx = conn.transaction().map_err(db_error)?;
        let project = visible_project(&tx, id)?;
        let entries = read_handoffs(&tx, id, &project.details.path, before_id, limit)?;
        Ok((project.updated_at, entries))
    }

    pub fn briefing(&self) -> Result<(Snapshot, HashMap<String, Handoff>)> {
        let mut conn = self.connection()?;
        let tx = conn.transaction().map_err(db_error)?;
        let snapshot = current_snapshot(&tx)?;
        let mut latest = HashMap::new();
        for project in &snapshot.projects {
            if let Some(handoff) =
                read_handoffs(&tx, &project.id, &project.details.path, None, 1)?.pop()
            {
                latest.insert(project.id.clone(), handoff);
            }
        }
        Ok((snapshot, latest))
    }
}

// Keep reports scoped to the folder they described, even if a ledger row is reassigned.
fn read_handoffs(
    conn: &Connection,
    id: &str,
    path: &str,
    before_id: Option<i64>,
    limit: usize,
) -> Result<Vec<Handoff>> {
    let mut query = conn.prepare_cached(
        "SELECT id, created_at, author, summary, verification, blocker, next_step, question, reply_to
         FROM project_handoffs WHERE project_id = ?1 AND path = ?2 AND id < ?3 ORDER BY id DESC LIMIT ?4"
    ).map_err(db_error)?;
    let rows = query
        .query_map(
            params![id, path, before_id.unwrap_or(i64::MAX), limit],
            |row| {
                Ok(Handoff {
                    id: row.get(0)?,
                    created_at: Timestamp(row.get(1)?),
                    entry: Entry {
                        author: row.get(2)?,
                        summary: row.get(3)?,
                        verification: row.get(4)?,
                        blocker: row.get(5)?,
                        next_step: row.get(6)?,
                        question: row.get(7)?,
                        reply_to: row.get(8)?,
                    },
                })
            },
        )
        .map_err(db_error)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
}
