//! Claude desktop app cloud sessions ("projects" chats with a local folder attached).
//!
//! The agent runs in the cloud and only calls tools on this PC, so no transcript is written
//! locally. What the app keeps is `remote-session-spaces.json`
//! (`{entries:[{sessionId, folders}]}`) plus a `main.log` line when a session (re)attaches its
//! folders. Each entry becomes one session whose cwd is its first folder, so it is attributed to
//! the same project as local sessions in that folder.

use crate::model::SessionKind;
use crate::session::{SessionState, TurnEnd};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

pub const SPACES_FILE: &str = "remote-session-spaces.json";
pub const TURN_REASON: &str = "cloud session; no local transcript";
const ATTACH_MARK: &str = "RemoteSessionFolders: cse_";

#[derive(Deserialize)]
struct Spaces {
    #[serde(default)]
    entries: Vec<SpaceEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpaceEntry {
    session_id: String,
    #[serde(default)]
    folders: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct ClaudeAppFile {
    pub sessions: Vec<SessionState>,
}

/// The part after the first `_` (`session_X` / `cse_X` -> `X`), used to match log lines.
fn id_suffix(id: &str) -> &str {
    id.split_once('_').map_or(id, |(_, s)| s)
}

/// Log directories of the desktop app: current (`%LOCALAPPDATA%\Claude\Logs`) and legacy
/// (`%APPDATA%\Claude\logs`, the parent of the sessions root).
pub fn log_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(local).join("Claude").join("Logs"));
    }
    if let Some(parent) = root.parent() {
        dirs.push(parent.join("logs"));
    }
    dirs
}

/// Latest attach time per session id suffix, from `main*.log` lines such as
/// `2026-11-22 21:49:33 [info] LocalAgentModeSessions.reattachRemoteSessionFolders: cse_X [1]`
/// (local time).
pub fn attach_times(log_dirs: &[PathBuf]) -> HashMap<String, DateTime<Utc>> {
    let mut out: HashMap<String, DateTime<Utc>> = HashMap::new();
    for dir in log_dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("main") && name.ends_with(".log")) {
                continue;
            }
            let Ok(f) = std::fs::File::open(entry.path()) else { continue };
            let mut reader = BufReader::new(f);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&buf);
                let Some((_, rest)) = line.split_once(ATTACH_MARK) else { continue };
                let suffix: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                let Some(ts) = line.get(..19).and_then(|t| NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").ok()) else {
                    continue;
                };
                let Some(t) = Local.from_local_datetime(&ts).earliest().map(|t| t.with_timezone(&Utc)) else { continue };
                if suffix.is_empty() {
                    continue;
                }
                let slot = out.entry(suffix).or_insert(t);
                if *slot < t {
                    *slot = t;
                }
            }
        }
    }
    out
}

impl ClaudeAppFile {
    /// Builds one session per entry. Activity time comes from the attach log; the newest entry
    /// (appended last) falls back to the file mtime. Entries with no known time are dropped,
    /// so old sessions do not all appear at the file's mtime.
    pub fn load(path: &Path, attach: &HashMap<String, DateTime<Utc>>) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let spaces: Spaces = serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok().map(DateTime::<Utc>::from);
        let last = spaces.entries.len().saturating_sub(1);
        let mut sessions = Vec::new();
        for (i, e) in spaces.entries.into_iter().enumerate() {
            let logged = attach.get(id_suffix(&e.session_id)).copied();
            let fallback = if i == last { mtime } else { None };
            let Some(at) = logged.max(fallback) else { continue };
            let mut s = SessionState::new(e.session_id, SessionKind::TopLevel);
            s.cwd = e.folders.into_iter().next();
            s.title = Some("Claude app (cloud)".into());
            s.started_at = Some(at);
            s.last_event_at = Some(at);
            s.turn = Some(Some(TurnEnd::Complete));
            s.turn_changed_at = Some(at);
            s.turn_reason = TURN_REASON.into();
            sessions.push(s);
        }
        Ok(Self { sessions })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lens-claude-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn attach_log_and_mtime_fallback() {
        let d = tmp("load");
        let logs = d.join("Logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("main1.log"),
            "2026-11-20 10:00:00 [info] LocalAgentModeSessions.reattachRemoteSessionFolders: cse_AAA [1]\n\
             2026-11-21 10:00:00 [info] LocalAgentModeSessions.reattachRemoteSessionFolders: cse_AAA [1]\n\
             2026-11-21 10:00:00 [info] unrelated line\n",
        )
        .unwrap();
        let file = d.join(SPACES_FILE);
        std::fs::write(
            &file,
            r#"{"entries":[
                {"sessionId":"session_OLD","folders":["D:\\old"]},
                {"sessionId":"session_AAA","folders":["D:\\a","D:\\b"],"memoryEnabled":false},
                {"sessionId":"session_NEW","folders":["D:\\new"]}
            ]}"#,
        )
        .unwrap();
        let attach = attach_times(&[logs]);
        let f = ClaudeAppFile::load(&file, &attach).unwrap();
        let ids: Vec<&str> = f.sessions.iter().map(|s| s.native_id.as_str()).collect();
        assert_eq!(ids, ["session_AAA", "session_NEW"]);
        let a = &f.sessions[0];
        assert_eq!(a.cwd.as_deref(), Some("D:\\a"));
        let want = Local.with_ymd_and_hms(2026, 11, 21, 10, 0, 0).unwrap().with_timezone(&Utc);
        assert_eq!(a.last_event_at, Some(want));
        assert!(f.sessions[1].last_event_at.is_some());
    }

    #[test]
    fn malformed_file_is_an_error() {
        let d = tmp("bad");
        let file = d.join(SPACES_FILE);
        std::fs::write(&file, "{not json").unwrap();
        assert!(ClaudeAppFile::load(&file, &HashMap::new()).is_err());
    }
}
