//! Cursor / Grok Build desktop keeps all local conversations in one SQLite database.
//! JSONL transcripts can lag until a turn ends. Read the live index in a single snapshot.

use crate::model::SessionKind;
use crate::redact::{shape, MAX_MESSAGE_CHARS, MAX_TOOL_INPUT_CHARS};
use crate::session::{OpenTool, SessionState, TurnEnd};
use crate::util::parse_ts;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Result};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

pub(crate) const DB: &str = "state.vscdb";

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Composer {
    status: String,
    unfinished_run_at: Option<i64>,
    full_conversation_headers_only: Vec<Value>,
    header_log: Option<HeaderLog>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeaderLog {
    chunk_count: usize,
    count: usize,
}

// Skip attachments, tool results, context and other potentially large fields.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bubble {
    text: Option<String>,
    tool_former_data: Option<Tool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tool {
    name: Option<String>,
    raw_args: Option<String>,
}

fn millis(v: &Value) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(v.as_i64()?)
}

fn read_key<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> Result<Option<T>> {
    let mut stmt = db.prepare_cached("SELECT value FROM cursorDiskKV WHERE key = ?1")?;
    Ok(stmt
        .query_row([key], |r| {
            Ok(r.get_ref(0)?
                .as_bytes()
                .ok()
                .and_then(|bytes| serde_json::from_slice(bytes).ok()))
        })
        .optional()?
        .flatten())
}

pub(crate) fn load(path: &Path, cutoff: Option<DateTime<Utc>>) -> Result<Vec<SessionState>> {
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA busy_timeout=250;")?;
    let tx = db.transaction()?;
    let tables: i64 = tx.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('composerHeaders', 'cursorDiskKV')",
        [], |r| r.get(0),
    )?;
    if tables != 2 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    // Never use the mtime of the shared DB as a session timestamp.
    let mut stmt = tx.prepare(
        "SELECT composerId, value, createdAt, lastUpdatedAt, isSubagent
         FROM composerHeaders WHERE isArchived = 0 AND COALESCE(lastUpdatedAt, createdAt) >= ?1",
    )?;
    let mut rows = stmt.query([cutoff.map_or(i64::MIN, |t| t.timestamp_millis())])?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next()? {
        let Ok(id) = row.get::<_, String>(0) else {
            continue;
        };
        let Some(h) = row
            .get_ref(1)?
            .as_bytes()
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        else {
            continue;
        };
        if id.is_empty()
            || h["isDraft"] == true
            || h["isEphemeral"] == true
            || h["agentLocation"]["type"]
                .as_str()
                .is_some_and(|t| t != "local")
        {
            continue;
        }
        let Some(data) = read_key::<Composer>(&tx, &format!("composerData:{id}"))? else {
            continue;
        };
        let kind = if row.get::<_, bool>(4).unwrap_or(false) {
            SessionKind::Subagent
        } else {
            SessionKind::TopLevel
        };
        let mut s = SessionState::new(id, kind);
        let uri = &h["workspaceIdentifier"]["uri"];
        if uri["scheme"].as_str().is_none_or(|scheme| scheme == "file") {
            s.cwd = uri["fsPath"]
                .as_str()
                .filter(|p| !p.is_empty())
                .or_else(|| {
                    uri["external"]
                        .as_str()
                        .filter(|p| p.starts_with("file:///"))
                })
                .map(str::to_owned);
        }
        s.title = h["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .map(|name| shape(name, MAX_MESSAGE_CHARS));
        for col in [2, 3] {
            s.touch(
                row.get::<_, i64>(col)
                    .ok()
                    .and_then(DateTime::from_timestamp_millis),
            );
        }

        // New versions split the ordered bubble index into numbered chunks. Do not
        // scan bubbleId:* directly: it also contains messages from discarded branches.
        let mut headers = data.full_conversation_headers_only;
        if let Some(log) = data.header_log {
            headers.clear();
            for i in 0..log.chunk_count {
                let key = format!("composerConvHeaders:{}:{i:06}", s.native_id);
                let Some(chunk) = read_key::<Vec<Value>>(&tx, &key)? else {
                    s.degraded = true;
                    break;
                };
                headers.extend(chunk);
            }
            if headers.len() != log.count || s.degraded {
                headers.truncate(log.count);
                s.degraded = true;
                s.diag("incomplete_cursor_headers");
            }
        }
        if headers.is_empty() && !s.degraded {
            continue;
        }
        read_messages(&tx, &headers, &mut s)?;
        let ts = s.last_event_at;
        if ts.is_none() {
            continue;
        }
        // While a turn is running Cursor may persist status=aborted and leave
        // lastUpdatedAt at turn start. unfinishedRunAt clears on completion.
        if h["hasBlockingPendingActions"] == true {
            s.end_turn(TurnEnd::Complete, ts, "pending action");
        } else if h["unfinishedRunAt"]
            .as_i64()
            .or(data.unfinished_run_at)
            .is_some_and(|t| t > 0)
            || matches!(data.status.as_str(), "generating" | "running" | "streaming")
        {
            s.start_turn(millis(&h["unfinishedRunAt"]), "cursor run");
        } else {
            match data.status.as_str() {
                "completed" => s.end_turn(TurnEnd::Complete, ts, "completed"),
                "aborted" | "cancelled" => s.end_turn(TurnEnd::Aborted, ts, "aborted"),
                "error" | "failed" => s.end_turn(TurnEnd::Error, ts, "error"),
                _ => s.degraded = true,
            }
        }
        if s.diagnostics.contains_key("incomplete_cursor_headers") {
            s.last_record_unreadable = true;
        }
        sessions.push(s);
    }
    Ok(sessions)
}

fn read_messages(db: &Connection, headers: &[Value], s: &mut SessionState) -> Result<()> {
    // The header index supplies counts and timestamps. Only fetch bodies needed
    // for the latest prompt, reply and active tool, even in long conversations.
    for h in headers.iter().rev() {
        s.touch(parse_ts(h.get("createdAt")));
        s.touch(millis(&h["startedAtMs"]));
        s.touch(millis(&h["completedAtMs"]));
        let group = &h["grouping"];
        let tool = !group["toolFormerTool"].is_null() || group["toolFormerStatus"].is_string();
        if tool {
            s.tool_calls += 1;
        }
        let role = h["type"].as_u64();
        let has_text = group["hasText"].as_bool().unwrap_or(group.is_null());
        let needs_text = has_text
            && match role {
                Some(1) => s.last_user.is_none(),
                Some(2) => s.last_assistant.is_none(),
                _ => false,
            };
        let active = s.open_tools.is_empty()
            && matches!(
                group["toolFormerStatus"].as_str(),
                Some("loading" | "running" | "pending")
            );
        if has_text && matches!(role, Some(1 | 2)) {
            s.step_count += 1;
        }
        if !needs_text && !active {
            continue;
        }
        let Some(id) = h["bubbleId"].as_str() else {
            continue;
        };
        let key = format!("bubbleId:{}:{id}", s.native_id);
        let Some(bubble) = read_key::<Bubble>(db, &key)? else {
            s.degraded = true;
            s.diag("missing_cursor_bubble");
            continue;
        };
        if needs_text {
            if let Some(text) = bubble.text.filter(|t| !t.trim().is_empty()) {
                let text = shape(&text, MAX_MESSAGE_CHARS);
                if role == Some(1) {
                    s.title.get_or_insert_with(|| text.clone());
                    s.last_user = Some(text);
                } else {
                    s.last_assistant = Some(text);
                }
            }
        }
        if active {
            if let Some(t) = bubble.tool_former_data {
                // Never fall back to displaying an arbitrary argument object.
                let args = t
                    .raw_args
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
                let input = args
                    .as_ref()
                    .and_then(|args| {
                        ["command", "path", "file_path", "pattern", "description"]
                            .iter()
                            .find_map(|k| args[*k].as_str())
                    })
                    .unwrap_or_default();
                s.open_tools.push(OpenTool {
                    call_id: id.to_owned(),
                    name: shape(t.name.as_deref().unwrap_or("tool"), MAX_MESSAGE_CHARS),
                    input: shape(input, MAX_TOOL_INPUT_CHARS),
                    started_at: parse_ts(h.get("createdAt")),
                });
            }
        }
    }
    Ok(())
}
