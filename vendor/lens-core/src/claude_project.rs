//! Project threads of the Claude desktop app that run on this PC over Remote Control.
//!
//! They write an ordinary Claude Code transcript, but the user's words arrive inside a `<wake>` or
//! `<relay>` envelope and the replies leave through a messaging tool, so neither shows up as plain
//! text. The thread name is kept by the app in `claude-code-sessions/<org>/<acct>/local_*.json`.

use crate::util::str_at;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

/// Name the app gives a thread before it has a real one.
const PLACEHOLDER_TITLE: &str = "Local session (from a project)";

pub fn is_placeholder_title(title: &str) -> bool {
    title.trim() == PLACEHOLDER_TITLE
}

/// Returns the envelope when `text` is one, skipping what may precede it: uploaded file mentions
/// (`@"path"`) and a `<project_claude_message>` wrapper.
pub fn envelope(text: &str) -> Option<&str> {
    let mut s = text.trim_start();
    while let Some(rest) = s.strip_prefix("@\"") {
        s = rest[rest.find('"')? + 1..].trim_start();
    }
    if s.starts_with("<project_claude_message ") {
        s = s[s.find('>')? + 1..].trim_start();
    }
    (s.starts_with("<wake ") || s.starts_with("<relay ")).then_some(s)
}

/// Per-session state of a project thread.
#[derive(Debug, Clone, Default)]
pub struct ThreadState {
    /// The current turn already posted its reply through a messaging tool.
    pub reply_posted: bool,
    /// When the user sent the request now shown.
    pub request_at: Option<DateTime<Utc>>,
    /// The title is a coordinator note; the user's first message replaces it.
    pub title_from_note: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub text: String,
    pub sent_at: Option<DateTime<Utc>>,
    /// False when the text is the coordinator's note.
    pub by_user: bool,
}

/// The latest message the user wrote in an envelope. A relay without one falls back to the
/// coordinator's note, which is then the request the thread works on.
pub fn request(envelope: &str) -> Option<Request> {
    let (tag, attr, time) = if envelope.starts_with("<wake ") {
        ("message", "from=\"human\"", " sent-at=\"")
    } else {
        ("cited", "author=\"user\"", " at=\"")
    };
    if let Some((attrs, text)) = last_element(envelope, tag, attr) {
        let sent_at = attrs
            .split_once(time)
            .and_then(|(_, t)| DateTime::parse_from_rfc3339(t.split('"').next()?).ok())
            .map(|t| t.with_timezone(&Utc));
        return Some(Request { text, sent_at, by_user: true });
    }
    last_element(envelope, "note", "").map(|(_, text)| Request { text, sent_at: None, by_user: false })
}

/// Attributes and body of the last non-empty `<tag …attr…>` element.
fn last_element<'a>(s: &'a str, tag: &str, attr: &str) -> Option<(&'a str, String)> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut rest = s;
    let mut found = None;
    while let Some(at) = rest.find(&open) {
        rest = &rest[at + open.len()..];
        if !rest.starts_with([' ', '>']) {
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let attrs = &rest[..gt];
        rest = &rest[gt + 1..];
        let Some(end) = rest.find(&close) else { break };
        if attrs.contains(attr) {
            found = body_text(&rest[..end]).map(|t| (attrs, t)).or(found);
        }
        rest = &rest[end + close.len()..];
    }
    found
}

/// Drops attachment elements and the envelope's indentation, and undoes entity escaping.
/// A message made only of attachments becomes their names.
fn body_text(body: &str) -> Option<String> {
    let mut text = String::new();
    let mut names = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("<attachment ") {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find('>').map_or(rest.len(), |i| i + 1);
        if let Some((_, n)) = rest[..end].split_once(" name=\"") {
            names.push(format!("[{}]", n.split('"').next().unwrap_or_default()));
        }
        rest = &rest[end..];
        rest = rest.strip_prefix("</attachment>").unwrap_or(rest);
    }
    text.push_str(rest);

    let indent = text
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let lines: Vec<&str> = text
        .lines()
        .enumerate()
        .map(|(i, l)| if i == 0 { l } else { l.get(indent..).unwrap_or("") })
        .collect();
    let text = unescape(lines.join("\n").trim());
    let text = strip_place(&text).to_string();
    let out = if text.is_empty() { names.join(" ") } else { text };
    (!out.is_empty()).then_some(out)
}

/// Drops the `[Local: work on my computer in "…"]` line the app puts before a message.
fn strip_place(text: &str) -> &str {
    text.strip_prefix("[Local: work on my computer in \"")
        .and_then(|r| r.split_once("\"]"))
        .map_or(text, |(_, r)| r.trim_start())
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Text of a tool call that posts a reply to the project thread. Checklist updates and messages
/// meant only for the coordinator are not replies.
pub fn posted_reply<'a>(tool: &str, input: &'a Value) -> Option<&'a str> {
    let text = match tool {
        "mcp__hearthbot__post_message" => str_at(input, &["text"]),
        "mcp__claude-code-remote__send_message" => {
            let reply = str_at(input, &["session_id"]) == Some("@parent")
                && str_at(input, &["visibility"]) == Some("posted_to_shared_channel")
                && input.get("live_status").is_none_or(Value::is_null);
            reply.then(|| str_at(input, &["message"])).flatten()
        }
        _ => None,
    }?;
    (!text.trim().is_empty()).then_some(text)
}

/// Title from a tool call that renames the thread.
pub fn renamed_title<'a>(tool: &str, input: &'a Value) -> Option<&'a str> {
    (tool == "mcp__hearthbot__rename_thread").then(|| str_at(input, &["title"])).flatten()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSession {
    cli_session_id: Option<String>,
    title: Option<String>,
    remote_control_spawn: Option<Spawn>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Spawn {
    #[serde(default)]
    project_thread_child: bool,
}

/// `(session id, thread name)` from the app's `local_*.json`. `Ok(None)` when the file is not a
/// project thread or has no real name yet.
pub fn app_thread_name(json: &[u8]) -> serde_json::Result<Option<(String, String)>> {
    let a: AppSession = serde_json::from_slice(json)?;
    if !a.remote_control_spawn.is_some_and(|s| s.project_thread_child) {
        return Ok(None);
    }
    let title = a.title.filter(|t| !t.trim().is_empty() && !is_placeholder_title(t));
    Ok(a.cli_session_id.zip(title))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn req(t: &str) -> Option<String> {
        envelope(t).and_then(request).map(|r| r.text)
    }

    #[test]
    fn wake_message_is_the_request() {
        let t = "<wake reason=\"mention\" current-time=\"x\">\n  <project id=\"c\" type=\"project\">\n    <message trigger=\"true\" from=\"human\" id=\"m\">a &lt;b&gt; を直して\n      二行目</message>\n  </project>\n</wake>\n";
        assert_eq!(req(t).as_deref(), Some("a <b> を直して\n二行目"));
    }

    #[test]
    fn app_prefix_is_dropped_and_time_is_read() {
        let t = "<wake reason=\"m\"><message from=\"human\" id=\"m\" sent-at=\"2026-12-20T05:18:02Z\">[Local: work on my computer in &#34;D:\\w&#34;] 確認して</message></wake>";
        let r = envelope(t).and_then(request).unwrap();
        assert_eq!(r.text, "確認して");
        assert_eq!(r.sent_at.unwrap().to_rfc3339(), "2026-12-20T05:18:02+00:00");
        assert!(r.by_user);
    }

    #[test]
    fn upload_mention_and_attachment_are_dropped() {
        let msg = |body: &str| format!("@\"C:\\up\\a.png\" <wake reason=\"mention\"><message from=\"human\" id=\"m\">{body}\n      <attachment kind=\"image\" name=\"a.png\" id=\"f\"></attachment>\n    </message></wake>");
        assert_eq!(req(&msg("これを付けたい")).as_deref(), Some("これを付けたい"));
        assert_eq!(req(&msg("")).as_deref(), Some("[a.png]"));
    }

    #[test]
    fn relay_uses_the_last_user_citation_only() {
        let t = "<relay from=\"coordinator\" session=\"s\">\n  <cited id=\"1\" author=\"user\" at=\"x\">\n      古い\n  </cited>\n  <cited id=\"2\" author=\"user\" at=\"x\">\n      一行目\n        字下げ\n  </cited>\n  <cited id=\"3\" author=\"coordinator\" at=\"x\">\n      Claude の文\n  </cited>\n  <note>\n      補足\n  </note>\n</relay>";
        assert_eq!(req(t).as_deref(), Some("一行目\n  字下げ"));
    }

    #[test]
    fn note_only_relay_falls_back_to_the_note() {
        let relay = "<relay from=\"coordinator\" session=\"s\">\n  <note>\n      記録を止めて\n  </note>\n</relay>";
        assert_eq!(req(relay).as_deref(), Some("記録を止めて"));
        let wrapped = format!("<project_claude_message session=\"s\" thread_id=\"t\">\n{relay}\n</project_claude_message>");
        assert_eq!(req(&wrapped).as_deref(), Some("記録を止めて"));
    }

    #[test]
    fn other_text_is_not_an_envelope() {
        for t in ["直して", "<system-reminder>x</system-reminder>", "説明 <relay from=\"c\"></relay>", "@\"C:\\a.png\" 見て", "@\"unterminated"] {
            assert!(envelope(t).is_none(), "{t}");
        }
        // Malformed envelopes yield nothing instead of panicking.
        for t in ["<wake reason=\"m\"><message from=\"human\"", "<relay from=\"c\"><cited author=\"user\">x", "<wake "] {
            assert_eq!(req(t), None, "{t}");
        }
    }

    #[test]
    fn only_channel_posts_are_replies() {
        let send = "mcp__claude-code-remote__send_message";
        let mut i = json!({"session_id":"@parent","visibility":"posted_to_shared_channel","message":"済み"});
        assert_eq!(posted_reply(send, &i), Some("済み"));
        i["live_status"] = json!("update");
        assert_eq!(posted_reply(send, &i), None);
        assert_eq!(posted_reply(send, &json!({"session_id":"@parent","visibility":"sent_to_shared_agent","message":"x"})), None);
        assert_eq!(posted_reply("mcp__hearthbot__post_message", &json!({"text":"返信"})), Some("返信"));
        assert_eq!(posted_reply("mcp__hearthbot__update_progress_checklist", &json!({"text":"x"})), None);
    }

    #[test]
    fn app_file_gives_names_of_project_threads_only() {
        let f = |title: &str, child: bool| {
            let v = json!({"cliSessionId":"s","title":title,"remoteControlSpawn":{"projectThreadChild":child}});
            app_thread_name(v.to_string().as_bytes()).unwrap()
        };
        assert_eq!(f("版上げ", true), Some(("s".into(), "版上げ".into())));
        assert_eq!(f(PLACEHOLDER_TITLE, true), None);
        assert_eq!(f("版上げ", false), None);
        assert_eq!(app_thread_name(b"{\"cliSessionId\":\"s\",\"title\":\"t\"}").unwrap(), None);
        assert!(app_thread_name(b"{").is_err());
    }
}
