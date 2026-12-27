use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use chrono::{DateTime, Utc};
use lens_core::{
    default_sources,
    model::{Agent, SessionKind, Snapshot, SourceState, UnifiedSession},
    project::display_path,
    Engine, SourceConfig,
};

pub const LOOKBACK_DAYS: u64 = 7;

/// Claude desktop app data. lens-core also needs this source to find the app's thread names.
const CLAUDE_APP_REMOTE: &str = "claude-app-remote";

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
        .filter(|source| {
            matches!(
                source.id.as_str(),
                "codex-local"
                    | "claude-local"
                    | "cursor-local"
                    | "agy-local"
                    | "agy-cli"
                    | "agy-ide"
                    | CLAUDE_APP_REMOTE
            )
        })
        .collect()
}

pub fn scan(sources: Vec<SourceConfig>, root: Option<&Path>, registered: &[String]) -> Discovery {
    let snapshot = refresh_sessions(&mut recent_engine(sources));
    let unavailable_sources = snapshot
        .sources
        .iter()
        .filter(|source| {
            !matches!(
                source.state,
                SourceState::Ok | SourceState::Empty | SourceState::NotInstalled
            )
        })
        .count();

    let mut folders = BTreeMap::new();
    let mut resolver = FolderResolver::default();
    let sessions: Vec<_> = snapshot
        .sessions
        .iter()
        .filter(|s| is_project_session(s))
        .collect();
    let mut wrappers = resolver.wrappers(registered.iter().map(String::as_str));
    wrappers.extend(
        resolver.wrappers(
            sessions
                .iter()
                .flat_map(|session| session.raw_paths.iter().map(String::as_str))
                .filter(|path| {
                    root.is_none_or(|scope| {
                        filesystem_path(path)
                            .is_some_and(|path| path_has_prefix(Path::new(&path), scope))
                    })
                }),
        ),
    );
    for session in sessions {
        let agent = match session.agent {
            Agent::Codex => "codex",
            Agent::ClaudeCode => "claude",
            Agent::Antigravity => "agy",
            Agent::Cursor => "cursor",
        };
        let last_activity = session
            .timestamps
            .last_active_at
            .as_deref()
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.timestamp_millis());
        for raw_path in &session.raw_paths {
            let Some(Folder {
                key, path, name, ..
            }) = resolver.working_folder(raw_path, &wrappers)
            else {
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

pub fn recent_engine(sources: Vec<SourceConfig>) -> Engine {
    Engine::new(sources).with_max_age(Duration::from_secs(LOOKBACK_DAYS * 86400))
}

pub fn refresh_sessions(engine: &mut Engine) -> Snapshot {
    engine.rescan();
    engine.poll_hot();
    engine.process_all();
    let now = Utc::now();
    let mut snapshot = engine.snapshot(now);
    // Its own sessions run in the cloud and have no local transcript; only the names are used.
    snapshot
        .sources
        .retain(|source| source.source_id != CLAUDE_APP_REMOTE);
    snapshot
        .sessions
        .retain(|session| session.source_id != CLAUDE_APP_REMOTE);
    // A recently touched database can still contain old conversations.
    let cutoff = now - chrono::TimeDelta::days(LOOKBACK_DAYS as i64);
    snapshot.sessions.retain(|session| {
        session
            .timestamps
            .last_active_at
            .as_deref()
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .is_none_or(|time| time >= cutoff)
    });
    snapshot
}

pub fn is_project_session(session: &UnifiedSession) -> bool {
    session.hierarchy.parent_uid.is_none()
        && matches!(
            session.hierarchy.kind,
            SessionKind::TopLevel | SessionKind::Fork
        )
}

#[derive(Clone)]
pub struct Folder {
    pub key: String,
    pub path: String,
    pub name: String,
    pub has_own_repo: bool,
}

#[derive(Default)]
pub struct FolderResolver {
    repositories: HashMap<PathBuf, bool>,
    candidates: HashMap<PathBuf, Option<Folder>>,
}

impl FolderResolver {
    pub fn registration_folder(&mut self, raw: &str) -> Result<Folder, &'static str> {
        let path = canonical_working_directory(raw).ok_or(
            "フォルダーを開けません。絶対パスとアクセス権を確認してください。WSL の場合はディストリビューション名も確認してください。",
        )?;
        self.candidate_at(Path::new(&path))
            .ok_or("Git リポジトリがあるフォルダーか、その親フォルダーを指定してください。")
    }

    pub fn candidate(&mut self, path: &str) -> Option<Folder> {
        self.registration_folder(path).ok()
    }

    fn candidate_at(&mut self, path: &Path) -> Option<Folder> {
        if let Some(folder) = self.candidates.get(path) {
            return folder.clone();
        }
        let has_own_repo = self.is_repository(path);
        if !has_own_repo && git_directory(path).is_some() {
            self.candidates.insert(path.to_owned(), None);
            return None;
        }
        let has_child_repo = !has_own_repo
            && fs::read_dir(path)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && entry.file_name() != ".git"
                        && self.is_repository(&entry.path())
                });
        let folder = (has_own_repo || has_child_repo).then(|| Folder {
            key: folder_key(path),
            path: path.to_string_lossy().into_owned(),
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            has_own_repo,
        });
        self.candidates.insert(path.to_owned(), folder.clone());
        folder
    }

    pub fn wrappers<'a>(&mut self, paths: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
        paths
            .into_iter()
            .filter_map(|path| self.candidate(path))
            .filter(|folder| !folder.has_own_repo)
            .map(|folder| folder.key)
            .collect()
    }

    pub fn working_folder(&mut self, path: &str, wrappers: &HashSet<String>) -> Option<Folder> {
        let path = PathBuf::from(canonical_working_directory(path)?);
        if wrappers.contains(&folder_key(&path)) {
            return self.candidate_at(&path);
        }
        if let Some(root) = path.ancestors().find(|dir| self.is_repository(dir)) {
            let folder = root
                .parent()
                .filter(|parent| wrappers.contains(&folder_key(parent)))
                .unwrap_or(root);
            return self.candidate_at(folder);
        }
        self.candidate_at(&path)
    }

    fn is_repository(&mut self, path: &Path) -> bool {
        *self
            .repositories
            .entry(path.to_owned())
            .or_insert_with(|| git_directory(path).is_some() && !is_submodule(path))
    }
}

pub fn folder_key(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some((distro, tail)) = wsl_share(&path) {
        // The distribution name is a Windows share, the rest is a Linux path.
        format!(r"\\wsl.localhost\{}{}", distro.to_lowercase(), tail)
    } else if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.into_owned()
    }
}

fn wsl_share(path: &str) -> Option<(&str, &str)> {
    let (host, share) = path.strip_prefix(r"\\")?.split_once('\\')?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, tail) = share.split_at(share.find('\\').unwrap_or(share.len()));
    (!distro.is_empty()).then_some((distro, tail))
}

// lens-core uses a label such as "repo (WSL: Ubuntu)" for display, not for I/O.
fn filesystem_path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if !raw.starts_with(r"\\") && !raw.starts_with("//") {
        return display_path(raw);
    }
    let path = raw.replace('/', r"\");
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None if path.starts_with(r"\\?\") => return display_path(raw),
        None => path,
    };
    match wsl_share(&path) {
        Some((distro, tail)) => Some(format!(r"\\wsl.localhost\{distro}{tail}")),
        None => Some(path),
    }
}

pub fn canonical_working_directory(raw: &str) -> Option<String> {
    let display = filesystem_path(raw)?;
    let path = Path::new(&display);
    if !path.is_absolute() || !path.is_dir() {
        return None;
    }
    let canonical = canonical_directory(path)?;
    Path::new(&canonical).file_name()?;
    Some(canonical)
}

fn git_directory(path: &Path) -> Option<PathBuf> {
    let marker = path.join(".git");
    let git_dir = if marker.is_dir() {
        marker
    } else if marker.is_file() {
        let link = fs::read_to_string(marker).ok()?;
        path.join(link.trim_end().strip_prefix("gitdir: ")?)
    } else {
        return None;
    };
    let common_dir = match fs::read_to_string(git_dir.join("commondir")) {
        Ok(link) => git_dir.join(link.trim_end()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(_) => return None,
    };
    (git_dir.join("HEAD").is_file() && common_dir.join("objects").is_dir()).then_some(git_dir)
}

fn is_submodule(path: &Path) -> bool {
    let Some((parent, git_dir)) = path
        .ancestors()
        .skip(1)
        .find_map(|dir| git_directory(dir).map(|git_dir| (dir, git_dir)))
    else {
        return false;
    };
    let relative = path.strip_prefix(parent).expect("parent is an ancestor");
    let git_path = relative
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/");
    let result = crate::setup::git_command(parent)
        .args([
            "--literal-pathspecs",
            "ls-files",
            "--stage",
            "-z",
            "--",
            &git_path,
        ])
        .stdin(Stdio::null())
        .output();
    match result {
        Ok(output) if output.status.success() => {
            output.stdout.split(|byte| *byte == 0).any(|entry| {
                let Some((metadata, tracked_path)) = std::str::from_utf8(entry)
                    .ok()
                    .and_then(|text| text.split_once('\t'))
                else {
                    return false;
                };
                metadata.starts_with("160000 ")
                    && folder_key(Path::new(tracked_path)) == folder_key(Path::new(&git_path))
            })
        }
        // Modern submodules store their Git directory under the enclosing repository.
        _ => git_directory(path)
            .and_then(|dir| dir.canonicalize().ok())
            .is_some_and(|dir| {
                git_dir
                    .join("modules")
                    .canonicalize()
                    .is_ok_and(|modules| dir.starts_with(modules))
            }),
    }
}

pub fn canonical_directory(path: &Path) -> Option<String> {
    let canonical = path.canonicalize().ok()?;
    filesystem_path(canonical.to_str()?)
}

fn path_has_prefix(path: &Path, root: &Path) -> bool {
    Path::new(&folder_key(path)).starts_with(folder_key(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_paths_keep_the_share_and_linux_case() {
        let repo = r"\\wsl.localhost\Ubuntu\home\dev\Repo";
        for path in [
            repo,
            r"\\wsl$\Ubuntu\home\dev\Repo",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\dev\Repo",
            "//WSL$/Ubuntu/home/dev/Repo",
        ] {
            assert_eq!(filesystem_path(path).as_deref(), Some(repo));
        }
        assert_eq!(
            folder_key(Path::new(repo)),
            folder_key(Path::new(r"\\wsl$\ubuntu\home\dev\Repo"))
        );
        assert_ne!(
            folder_key(Path::new(repo)),
            folder_key(Path::new(r"\\wsl$\Ubuntu\home\dev\repo"))
        );
        assert_eq!(
            filesystem_path(r"\\?\UNC\server\share\work").as_deref(),
            Some(r"\\server\share\work")
        );
        assert_eq!(filesystem_path(r"\\?\D:\work").as_deref(), Some(r"D:\work"));
        #[cfg(windows)]
        {
            assert!(path_has_prefix(
                Path::new(repo),
                Path::new(r"\\wsl$\ubuntu\home\dev")
            ));
            assert!(!path_has_prefix(
                Path::new(repo),
                Path::new(r"\\wsl$\Ubuntu\home\Dev")
            ));
        }
    }
}
