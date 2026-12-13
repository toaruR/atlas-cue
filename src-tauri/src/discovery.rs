use std::{collections::BTreeMap, path::Path, time::Duration};

use chrono::{DateTime, Utc};
use lens_core::{
    default_sources,
    model::{Agent, SessionKind, SourceState},
    project::{display_path, ProjectResolver},
    Engine, SourceConfig,
};

pub const LOOKBACK_DAYS: u64 = 7;

#[derive(Debug)]
pub struct Observation {
    pub key: String,
    pub path: String,
    pub name: String,
    pub agent: &'static str,
    pub last_activity: Option<i64>,
}

pub struct Discovery {
    pub observations: Vec<Observation>,
    pub unavailable_sources: usize,
}

pub fn local_sources() -> Vec<SourceConfig> {
    default_sources()
        .into_iter()
        .filter(|source| matches!(source.id.as_str(), "codex-local" | "claude-local"))
        .collect()
}

pub fn scan(sources: Vec<SourceConfig>, root: Option<&Path>) -> Discovery {
    let mut engine = Engine::new(sources).with_max_age(Duration::from_secs(LOOKBACK_DAYS * 86400));
    engine.rescan();
    engine.process_all();
    let snapshot = engine.snapshot(Utc::now());
    let unavailable_sources = snapshot
        .sources
        .iter()
        .filter(|source| !matches!(source.state, SourceState::Ok | SourceState::Empty))
        .count();

    let mut folders = BTreeMap::new();
    let mut resolver = ProjectResolver::default();
    for session in snapshot.sessions {
        if session.hierarchy.parent_uid.is_some()
            || session.hierarchy.kind == SessionKind::Automated
        {
            continue;
        }
        let agent = match session.agent {
            Agent::Codex => "codex",
            Agent::ClaudeCode => "claude",
            Agent::Antigravity => continue,
        };
        let last_activity = session
            .timestamps
            .last_active_at
            .as_deref()
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.timestamp_millis());
        for project in session.projects {
            let Some((key, path, name)) = folder(&project.display_path, &mut resolver) else {
                continue;
            };
            if root.is_some_and(|scope| !path_has_prefix(Path::new(&path), scope)) {
                continue;
            }
            let observation = folders.entry((key.clone(), agent)).or_insert(Observation {
                key,
                path,
                name,
                agent,
                last_activity,
            });
            observation.last_activity = observation.last_activity.max(last_activity);
        }
    }
    Discovery {
        observations: folders.into_values().collect(),
        unavailable_sources,
    }
}

pub fn folder(path: &str, resolver: &mut ProjectResolver) -> Option<(String, String, String)> {
    let path = Path::new(path);
    if !path.is_absolute() || !path.is_dir() {
        return None;
    }
    let canonical = canonical_directory(path)?;
    let project = resolver.resolve(&canonical)?;
    if Path::new(&project.display_path).parent().is_none() {
        return None;
    }
    Some((project.key, project.display_path, project.name))
}

pub fn canonical_directory(path: &Path) -> Option<String> {
    let canonical = path.canonicalize().ok()?;
    let path = canonical.to_str()?;
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{unc}"));
    }
    display_path(path)
}

fn path_has_prefix(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let path = path.to_string_lossy().to_lowercase();
        let root = root.to_string_lossy().to_lowercase();
        Path::new(&path).starts_with(Path::new(&root))
    } else {
        path.starts_with(root)
    }
}
