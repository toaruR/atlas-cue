use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use lens_core::{model::Agent, redact, Engine};
use serde::Serialize;

use crate::{
    discovery, snapshot,
    store::{ContextField, Project},
};

const DOCUMENT_LIMIT: usize = 8;
const SESSION_LIMIT: usize = 5;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    project: snapshot::ExportedProject,
    missing_fields: Vec<ContextField>,
    documents: Vec<Document>,
    sessions: Vec<Session>,
}

impl Evidence {
    pub fn source_refs(&self) -> Vec<String> {
        self.documents
            .iter()
            .map(|doc| &doc.source)
            .chain(self.sessions.iter().map(|session| &session.source))
            .cloned()
            .collect()
    }
}

#[derive(Serialize)]
struct Document {
    source: String,
    excerpt: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    source: String,
    agent: Agent,
    last_activity: Option<snapshot::Timestamp>,
    title: Option<String>,
    last_user_message: Option<String>,
    last_assistant_message: Option<String>,
}

pub fn collect(project: Project, engine: &mut Engine, include_when_complete: bool) -> Evidence {
    let missing_fields: Vec<_> = ContextField::ALL
        .into_iter()
        .filter(|field| field.value(&project.details).trim().is_empty())
        .collect();
    let mut evidence = Evidence {
        project: project.into(),
        missing_fields,
        documents: Vec::new(),
        sessions: Vec::new(),
    };
    if evidence.missing_fields.is_empty() && !include_when_complete {
        return evidence;
    }
    let path = &evidence.project.details.path;
    let mut resolver = discovery::FolderResolver::default();
    let Some(folder) = resolver.candidate(path) else {
        return evidence;
    };
    let wrappers = resolver.wrappers([path.as_str()]);

    evidence.documents = read_documents(Path::new(path));
    evidence.sessions = discovery::refresh_sessions(engine)
        .sessions
        .into_iter()
        .filter(|session| {
            discovery::is_project_session(session)
                && session.raw_paths.iter().any(|path| {
                    resolver
                        .working_folder(path, &wrappers)
                        .is_some_and(|matched| matched.key == folder.key)
                })
        })
        .filter(|session| {
            let task = &session.current_task;
            task.title.is_some()
                || task.last_user_message.is_some()
                || task.last_assistant_message.is_some()
        })
        .take(SESSION_LIMIT)
        .map(|session| Session {
            source: format!("session:{}", session.session_uid),
            agent: session.agent,
            last_activity: session
                .timestamps
                .last_active_at
                .as_deref()
                .and_then(snapshot::Timestamp::parse),
            title: session.current_task.title,
            last_user_message: session.current_task.last_user_message,
            last_assistant_message: session.current_task.last_assistant_message,
        })
        .collect();
    evidence
}

fn read_documents(path: &Path) -> Vec<Document> {
    let Ok(root) = path.canonicalize() else {
        return Vec::new();
    };
    let mut candidates: Vec<PathBuf> = ["README.md", "README.txt", "docs/README.md"]
        .into_iter()
        .map(|name| root.join(name))
        .collect();
    for folder in [
        "docs/spec",
        "docs/plans",
        "docs",
        "docs/decisions",
        "docs/guides",
    ] {
        let Ok(directory) = root.join(folder).canonicalize() else {
            continue;
        };
        if !directory.starts_with(&root) {
            continue;
        }
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        let mut markdown: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            })
            .collect();
        markdown.sort_by_cached_key(|entry| {
            (
                std::cmp::Reverse(entry.metadata().and_then(|meta| meta.modified()).ok()),
                entry.file_name(),
            )
        });
        candidates.extend(
            markdown
                .into_iter()
                .take(DOCUMENT_LIMIT)
                .map(|entry| entry.path()),
        );
    }
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter_map(|path| {
            let canonical = path.canonicalize().ok()?;
            let relative = canonical.strip_prefix(&root).ok()?;
            if !canonical.is_file() || !seen.insert(canonical.clone()) {
                return None;
            }
            let mut bytes = Vec::new();
            File::open(&canonical)
                .ok()?
                .take(12_000)
                .read_to_end(&mut bytes)
                .ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let excerpt = redact::shape(&text, 2_500);
            (!excerpt.is_empty()).then(|| Document {
                source: format!("document:{}", relative.to_string_lossy().replace('\\', "/")),
                excerpt,
            })
        })
        .take(DOCUMENT_LIMIT)
        .collect()
}
