//! Thread-name caches: Codex `session_index.jsonl` and the Claude desktop app's `local_*.json`.

use super::sources::CLAUDE_APP_REMOTE;
use super::Engine;
use crate::claude_project;
use crate::model::Agent;
use crate::session::SessionState;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Codex `session_index.jsonl` cache entry: (mtime, len, id -> thread_name).
pub(super) type ThreadNameCache = (Option<std::time::SystemTime>, u64, HashMap<String, String>);

/// One app session file: ((mtime, len), (session id, thread name)).
pub(super) type AppThreadName = ((Option<std::time::SystemTime>, u64), Option<(String, String)>);

/// Parses `session_index.jsonl`; later lines win, blank names are ignored.
fn parse_session_index(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let (Some(id), Some(name)) = (v.get("id").and_then(Value::as_str), v.get("thread_name").and_then(Value::as_str)) else { continue };
        if !name.trim().is_empty() {
            m.insert(id.to_string(), name.to_string());
        }
    }
    m
}

impl Engine {
    /// Refreshes the Codex thread-name cache (the index sits beside the `sessions` root).
    pub(super) fn refresh_thread_names(&mut self) {
        self.refresh_app_thread_names();
        for (i, src) in self.sources.iter().enumerate() {
            if src.agent != Agent::Codex {
                continue;
            }
            let path = src.root.parent().map(|p| p.join("session_index.jsonl"));
            let meta = path.as_ref().and_then(|p| std::fs::metadata(p).ok());
            let key = (meta.as_ref().and_then(|m| m.modified().ok()), meta.as_ref().map_or(0, |m| m.len()));
            if self.thread_names.get(&i).is_some_and(|c| (c.0, c.1) == key) {
                continue;
            }
            let names = match (&meta, &path) {
                (Some(_), Some(p)) => std::fs::read(p).map(|b| parse_session_index(&String::from_utf8_lossy(&b))).unwrap_or_default(),
                _ => HashMap::new(),
            };
            self.thread_names.insert(i, (key.0, key.1, names));
        }
    }

    /// Reads changed `claude-code-sessions/<org>/<acct>/local_*.json` files, which sit beside the
    /// app's cloud session root.
    fn refresh_app_thread_names(&mut self) {
        let Some(root) = self
            .sources
            .iter()
            .find(|s| s.id == CLAUDE_APP_REMOTE)
            .and_then(|s| s.root.parent())
            .map(|p| p.join("claude-code-sessions"))
        else {
            return;
        };
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for entry in walkdir::WalkDir::new(root).min_depth(3).max_depth(3).into_iter().flatten() {
            let name = entry.file_name().to_string_lossy();
            if !(name.starts_with("local_") && name.ends_with(".json")) {
                continue;
            }
            let path = entry.path().to_path_buf();
            seen.insert(path.clone());
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let key = (meta.modified().ok(), meta.len());
            if self.app_thread_names.get(&path).is_some_and(|c| c.0 == key) {
                continue;
            }
            // A file caught mid-write keeps its previous name and is read again next time.
            if let Some(name) = std::fs::read(&path).ok().and_then(|b| claude_project::app_thread_name(&b).ok()) {
                self.app_thread_names.insert(path, (key, name));
            }
        }
        self.app_thread_names.retain(|p, _| seen.contains(p));
    }

    /// Name kept outside the transcript. A Claude title set explicitly in the transcript wins.
    pub(super) fn thread_name(&self, source: usize, s: &SessionState) -> Option<&str> {
        if let Some(t) = self.thread_names.get(&source).and_then(|c| c.2.get(&s.native_id)) {
            return Some(t);
        }
        if self.sources[source].agent != Agent::ClaudeCode || s.title_rank >= 3 {
            return None;
        }
        self.app_thread_names.values().filter_map(|c| c.1.as_ref()).find(|(id, _)| *id == s.native_id).map(|(_, t)| t.as_str())
    }
}
