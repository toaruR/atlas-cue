use std::{
    collections::BTreeMap,
    num::NonZeroU16,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use chrono::Utc;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::discovery::{self, Observation};
use crate::setup::SetupCommand;
use crate::snapshot;

pub mod handoffs;
pub mod reviews;

pub(crate) type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectDraft {
    pub name: String,
    pub path: String,
    pub status: Option<ProjectStatus>,
    pub priority: Option<NonZeroU16>,
    pub purpose: String,
    pub goal: String,
    pub progress: String,
    pub next_step: String,
    pub remaining_tasks: Vec<RemainingTask>,
    pub links: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemainingTask {
    pub title: String,
    pub importance: Option<Importance>,
    pub priority: Option<NonZeroU16>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Importance {
    High,
    Medium,
    Low,
}

impl ProjectDraft {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err("プロジェクト名を入力してください。".into());
        }
        if self
            .remaining_tasks
            .iter()
            .any(|task| task.title.trim().is_empty())
        {
            return Err("残タスクの内容を入力してください。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(usize)]
pub enum ProjectStatus {
    NotStarted = 0,
    InProgress = 1,
    Waiting = 2,
    OnHold = 3,
    Completed = 4,
}

impl ProjectStatus {
    pub(crate) const ALL: [Self; 5] = [
        Self::NotStarted,
        Self::InProgress,
        Self::Waiting,
        Self::OnHold,
        Self::Completed,
    ];

    fn from_index(index: usize) -> rusqlite::Result<Self> {
        Self::ALL
            .get(index)
            .copied()
            .ok_or(rusqlite::Error::IntegralValueOutOfRange(12, index as i64))
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    #[serde(default)]
    pub task_review: reviews::TaskReview,
    #[serde(flatten)]
    pub details: ProjectDraft,
    pub sources: Vec<String>,
    pub updated_at: i64,
    pub last_activity: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context_sources: BTreeMap<ContextField, ContextSource>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextField {
    Purpose,
    Goal,
    Progress,
    NextStep,
}

impl ContextField {
    pub const ALL: [Self; 4] = [Self::Purpose, Self::Goal, Self::Progress, Self::NextStep];

    pub fn value(self, draft: &ProjectDraft) -> &str {
        match self {
            Self::Purpose => &draft.purpose,
            Self::Goal => &draft.goal,
            Self::Progress => &draft.progress,
            Self::NextStep => &draft.next_step,
        }
    }

    fn set(self, draft: &mut ProjectDraft, value: String) {
        match self {
            Self::Purpose => draft.purpose = value,
            Self::Goal => draft.goal = value,
            Self::Progress => draft.progress = value,
            Self::NextStep => draft.next_step = value,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSource {
    pub sources: Vec<String>,
    pub inferred_at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestion {
    pub value: String,
    pub sources: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FillReport {
    filled: Vec<ContextField>,
    already_filled: Vec<ContextField>,
    snapshot_updated: bool,
}

pub struct SaveReport {
    pub project_id: String,
    pub updated_at: i64,
    pub snapshot_updated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub projects: Vec<Project>,
    pub setup_commands: Vec<SetupCommand>,
    pub scan_root: Option<String>,
    pub last_scan: Option<i64>,
    pub lookback_days: u64,
    pub export_failed: bool,
}

pub struct Store {
    connection: Mutex<Connection>,
    snapshot_path: PathBuf,
    export_failed: AtomicBool,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::initialize(path, Connection::open(path).map_err(db_error)?)
    }

    pub fn open_existing(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(db_error)?;
        Self::initialize(path, conn)
    }

    fn initialize(path: &Path, mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(db_error)?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             BEGIN;
             CREATE TABLE IF NOT EXISTS projects (
               id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL DEFAULT '',
               path_key TEXT UNIQUE, purpose TEXT NOT NULL DEFAULT '',
               goal TEXT NOT NULL DEFAULT '', progress TEXT NOT NULL DEFAULT '',
               next_step TEXT NOT NULL DEFAULT '', links TEXT NOT NULL DEFAULT '',
               updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS observations (
               project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
               agent TEXT NOT NULL CHECK (agent IN ('codex', 'claude')), last_activity INTEGER,
               PRIMARY KEY (project_id, agent)
             );
             CREATE TABLE IF NOT EXISTS project_handoffs (
               id INTEGER PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
               path TEXT NOT NULL, created_at INTEGER NOT NULL, author TEXT NOT NULL, summary TEXT NOT NULL,
               verification TEXT, blocker TEXT, next_step TEXT, question TEXT,
               reply_to INTEGER REFERENCES project_handoffs(id)
             );
             CREATE INDEX IF NOT EXISTS handoffs_by_project ON project_handoffs(project_id, path, id);
             CREATE TABLE IF NOT EXISTS project_task_reviews (
               project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
               state TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS scan_exclusions (
               path_key TEXT PRIMARY KEY NOT NULL
             );
             CREATE TABLE IF NOT EXISTS scan_settings (
               id INTEGER PRIMARY KEY CHECK(id = 1), scan_root TEXT, last_scan INTEGER
             );
             CREATE TABLE IF NOT EXISTS setup_commands (
               id TEXT PRIMARY KEY, label TEXT NOT NULL, program TEXT NOT NULL,
               working_directory TEXT NOT NULL, args TEXT NOT NULL
             );
             INSERT OR IGNORE INTO scan_settings (id) VALUES (1);
             COMMIT;",
        )
        .map_err(db_error)?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let version: u32 = tx
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(db_error)?;
        if version < 2 {
            tx.execute(
                "ALTER TABLE projects ADD COLUMN context_sources TEXT NOT NULL DEFAULT '{}'",
                [],
            )
            .map_err(db_error)?;
            tx.pragma_update(None, "user_version", 2)
                .map_err(db_error)?;
        }
        if version < 3 {
            tx.execute(
                "ALTER TABLE projects ADD COLUMN status INTEGER CHECK (status BETWEEN 0 AND 4)",
                [],
            )
            .map_err(db_error)?;
            tx.pragma_update(None, "user_version", 3)
                .map_err(db_error)?;
        }
        if version < 4 {
            tx.execute(
                "ALTER TABLE projects ADD COLUMN remaining_tasks TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .map_err(db_error)?;
            tx.pragma_update(None, "user_version", 4)
                .map_err(db_error)?;
        }
        if version < 5 {
            // Rebuild the table to widen its agent CHECK without losing past observations.
            tx.execute_batch(
                "ALTER TABLE projects ADD COLUMN priority INTEGER CHECK (priority BETWEEN 1 AND 65535);
                 ALTER TABLE observations RENAME TO observations_v4;
                 CREATE TABLE observations (
                   project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                   agent TEXT NOT NULL CHECK (agent IN ('codex', 'claude', 'agy', 'cursor')),
                   last_activity INTEGER, PRIMARY KEY (project_id, agent)
                 );
                 INSERT INTO observations (project_id, agent, last_activity)
                   SELECT project_id, agent, last_activity FROM observations_v4;
                 DROP TABLE observations_v4;",
            )
            .map_err(db_error)?;
            tx.pragma_update(None, "user_version", 5)
                .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        let store = Self {
            connection: Mutex::new(conn),
            snapshot_path: path.with_file_name(snapshot::FILE_NAME),
            export_failed: AtomicBool::new(false),
        };
        let _ = store.export_projects();
        Ok(store)
    }

    fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| "台帳を開けませんでした。".to_owned())
    }

    pub fn snapshot_updated(&self) -> bool {
        !self.export_failed.load(Ordering::Relaxed)
    }

    pub fn data_version(&self) -> Result<i64> {
        self.connection()?
            .pragma_query_value(None, "data_version", |row| row.get(0))
            .map_err(db_error)
    }

    pub fn dashboard(&self) -> Result<Dashboard> {
        let conn = self.connection()?;
        let (scan_root, last_scan) = conn
            .query_row(
                "SELECT scan_root, last_scan FROM scan_settings WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(db_error)?;
        Ok(Dashboard {
            projects: visible_projects(&conn)?,
            setup_commands: read_setup_commands(&conn)?,
            scan_root,
            last_scan,
            lookback_days: discovery::LOOKBACK_DAYS,
            export_failed: self.export_failed.load(Ordering::Relaxed),
        })
    }

    pub fn project(&self, id: &str) -> Result<Project> {
        visible_project(&*self.connection()?, id)
    }

    pub fn snapshot(&self) -> Result<snapshot::Snapshot> {
        let mut conn = self.connection()?;
        let tx = conn.transaction().map_err(db_error)?;
        current_snapshot(&tx)
    }

    pub fn registered_paths(&self) -> Result<Vec<String>> {
        let conn = self.connection()?;
        let mut query = conn
            .prepare("SELECT path FROM projects WHERE path_key IS NOT NULL")
            .map_err(db_error)?;
        let rows = query.query_map([], |row| row.get(0)).map_err(db_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
    }

    pub fn fill_context(
        &self,
        id: &str,
        path: &str,
        updates: BTreeMap<ContextField, Suggestion>,
    ) -> Result<FillReport> {
        if updates.is_empty()
            || updates.values().any(|entry| {
                let text = entry.value.trim();
                text.is_empty()
                    || text.chars().count() > 1_200
                    || entry.sources.is_empty()
                    || entry.sources.len() > 8
            })
        {
            return Err(
                "根拠付きの補完内容を入力してください。各項目は1,200文字、根拠は8件までです。"
                    .into(),
            );
        }
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let mut project = visible_project(&tx, id)?;
        if project.details.path != path {
            return Err(
                "プロジェクトのフォルダーが変わりました。根拠を取得し直してください。".into(),
            );
        }

        let now = Utc::now().timestamp_millis();
        let mut filled = Vec::new();
        let mut already_filled = Vec::new();
        for (field, entry) in updates {
            if !field.value(&project.details).trim().is_empty() {
                already_filled.push(field);
                continue;
            }
            field.set(
                &mut project.details,
                lens_core::redact::sanitize(entry.value.trim(), lens_core::redact::Field::Text),
            );
            project.context_sources.insert(
                field,
                ContextSource {
                    sources: entry.sources,
                    inferred_at: now,
                },
            );
            filled.push(field);
        }
        if !filled.is_empty() {
            let draft = project.details;
            let sources = serde_json::to_string(&project.context_sources)
                .map_err(|_| "補完の根拠を保存できませんでした。")?;
            tx.execute(
                "UPDATE projects SET purpose = ?2, goal = ?3, progress = ?4, next_step = ?5,
                 context_sources = ?6, updated_at = MAX(?7, updated_at + 1) WHERE id = ?1",
                params![
                    id,
                    draft.purpose,
                    draft.goal,
                    draft.progress,
                    draft.next_step,
                    sources,
                    now
                ],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        let snapshot_updated = if !filled.is_empty() || self.export_failed.load(Ordering::Relaxed) {
            self.publish_snapshot(&mut conn).is_ok()
        } else {
            true
        };
        Ok(FillReport {
            filled,
            already_filled,
            snapshot_updated,
        })
    }

    pub fn export_projects(&self) -> Result<String> {
        let mut conn = self.connection()?;
        self.publish_snapshot(&mut conn)?;
        Ok(self.snapshot_path.to_string_lossy().into_owned())
    }

    fn publish_snapshot(&self, conn: &mut Connection) -> Result<()> {
        let result = (|| {
            // Hold SQLite's writer reservation through replacement, including across app instances.
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_error)?;
            snapshot::write(&self.snapshot_path, &current_snapshot(&tx)?).map_err(|error| {
                eprintln!("atlas-cue export: {error}");
                "JSON を書き出せませんでした。".to_owned()
            })?;
            tx.commit().map_err(db_error)
        })();
        self.export_failed.store(result.is_err(), Ordering::Relaxed);
        result
    }

    pub fn setup_commands(&self) -> Result<Vec<SetupCommand>> {
        read_setup_commands(&*self.connection()?)
    }

    pub fn set_setup_commands(&self, mut commands: Vec<SetupCommand>) -> Result<()> {
        let mut ids = std::collections::HashSet::new();
        for command in &mut commands {
            command.validate()?;
            if Uuid::parse_str(&command.id).is_err() || !ids.insert(command.id.clone()) {
                return Err("連動コマンドの識別子が重複または不正です。".into());
            }
        }
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        tx.execute("DELETE FROM setup_commands", [])
            .map_err(db_error)?;
        for command in &commands {
            insert_setup_command(&tx, command)?;
        }
        tx.commit().map_err(db_error)
    }

    pub fn verify_project_folder(&self, id: &str, path: &str) -> Result<()> {
        let project = self.project(id)?;
        let mut resolver = discovery::FolderResolver::default();
        let wrappers = resolver.wrappers([project.details.path.as_str()]);
        let folder = resolver
            .working_folder(path, &wrappers)
            .ok_or("追加フォルダーが見つかりません。")?;
        if folder.key == discovery::folder_key(Path::new(&project.details.path)) {
            Ok(())
        } else {
            Err("登録済みプロジェクトと追加フォルダーが一致しません。".into())
        }
    }

    pub fn scan_root(&self) -> Result<Option<String>> {
        self.connection()?
            .query_row(
                "SELECT scan_root FROM scan_settings WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    pub fn set_scan_root(&self, value: &str) -> Result<()> {
        let root = value.trim();
        let path = Path::new(root);
        let root = if root.is_empty() {
            None
        } else {
            if !path.is_absolute() || !path.is_dir() {
                return Err("検出範囲には実在するフォルダーの絶対パスを指定してください。".into());
            }
            Some(
                discovery::canonical_directory(path)
                    .ok_or("フォルダーのパスを解決できませんでした。")?,
            )
        };
        self.connection()?
            .execute(
                "UPDATE scan_settings SET scan_root = ?1 WHERE id = 1",
                [root],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn save(&self, id: Option<&str>, draft: ProjectDraft) -> Result<String> {
        self.save_at_revision(id, draft, None)
            .map(|report| report.project_id)
    }

    pub fn delete_project(&self, id: &str, expected_updated_at: i64) -> Result<()> {
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        // Only the ledger owns these rows. Never use the project path as a deletion target.
        let (key, path): (Option<String>, String) = tx
            .query_row(
                "DELETE FROM projects WHERE id = ?1 AND updated_at = ?2 RETURNING path_key, path",
                params![id, expected_updated_at],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(db_error)?
            .ok_or(
                "プロジェクトが更新または削除されました。一覧で最新の状態を確認してください。",
            )?;
        let key = key.unwrap_or_else(|| discovery::folder_key(Path::new(&path)));
        tx.execute(
            "INSERT OR IGNORE INTO scan_exclusions (path_key) VALUES (?1)",
            [key],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        let _ = self.publish_snapshot(&mut conn);
        Ok(())
    }

    pub fn save_at_revision(
        &self,
        id: Option<&str>,
        draft: ProjectDraft,
        expected_updated_at: Option<i64>,
    ) -> Result<SaveReport> {
        self.save_with_task_ids(id, draft, expected_updated_at, None)
    }

    /// Registers a project for an agent. Only a person can bring back a folder removed in the app.
    pub fn create_unless_excluded(&self, draft: ProjectDraft) -> Result<SaveReport> {
        self.write_project(None, draft, None, None, false)
    }

    pub fn save_with_task_ids(
        &self,
        id: Option<&str>,
        draft: ProjectDraft,
        expected_updated_at: Option<i64>,
        task_ids: Option<Vec<Option<String>>>,
    ) -> Result<SaveReport> {
        self.write_project(id, draft, expected_updated_at, task_ids, true)
    }

    fn write_project(
        &self,
        id: Option<&str>,
        mut draft: ProjectDraft,
        expected_updated_at: Option<i64>,
        task_ids: Option<Vec<Option<String>>>,
        clear_exclusion: bool,
    ) -> Result<SaveReport> {
        draft.validate()?;
        let name = draft.name.trim();
        for task in &mut draft.remaining_tasks {
            task.title = task.title.trim().to_owned();
        }
        let path = draft.path.trim();
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let existing: Option<(String, i64)> = match id {
            Some(id) => Some(
                tx.query_row(
                    "SELECT path_key, updated_at, path FROM projects WHERE id = ?1",
                    [id],
                    |row| {
                        let key = match row.get::<_, Option<String>>(0)? {
                            Some(key) => key,
                            None => discovery::folder_key(Path::new(&row.get::<_, String>(2)?)),
                        };
                        Ok((key, row.get(1)?))
                    },
                )
                .optional()
                .map_err(db_error)?
                .ok_or("プロジェクトが見つかりません。")?,
            ),
            None => None,
        };
        if expected_updated_at.is_some_and(|expected| {
            existing
                .as_ref()
                .is_some_and(|(_, actual)| *actual != expected)
        }) {
            return Err(
                "編集中にプロジェクトが更新されました。最新の内容を取得し、変更内容を確認してください。"
                    .into(),
            );
        }
        let mut resolver = discovery::FolderResolver::default();
        let folder = resolver.registration_folder(path)?;
        let path = folder.path;
        let key = folder.key;
        let owner: Option<String> = tx
            .query_row(
                "SELECT id FROM projects WHERE path_key = ?1",
                [&key],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        if owner.as_deref().is_some_and(|owner| Some(owner) != id) {
            return Err(
                "このフォルダーは登録済みです。一覧から該当プロジェクトを編集できます。".into(),
            );
        }
        if !clear_exclusion {
            let excluded: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM scan_exclusions WHERE path_key = ?1)",
                    [&key],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            if excluded {
                return Err(
                    "このフォルダーは台帳から削除されています。再登録するには、アプリの「新規追加」から登録してください。"
                        .into(),
                );
            }
        }
        if folder.has_own_repo {
            if let Some(parent) = Path::new(&path).parent() {
                let registered: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM projects WHERE path_key = ?1 AND id IS NOT ?2)",
                    params![discovery::folder_key(parent), id],
                    |row| row.get(0),
                ).map_err(db_error)?;
                if registered
                    && resolver
                        .candidate(parent.to_string_lossy().as_ref())
                        .is_some_and(|folder| !folder.has_own_repo)
                {
                    return Err("親フォルダーがプロジェクトとして登録済みです。".into());
                }
            }
        }
        let now = Utc::now().timestamp_millis();
        let (mut review, saved_tasks) = reviews::TaskReview::load(&tx, id)?;
        let unchanged = saved_tasks == draft.remaining_tasks;
        let path_changed = existing.as_ref().is_some_and(|(old, _)| old != &key);
        review.reconcile(
            &mut draft.remaining_tasks,
            task_ids,
            path_changed,
            unchanged,
        )?;
        let tasks = serde_json::to_string(&draft.remaining_tasks)
            .map_err(|_| "残タスクを保存できませんでした。")?;
        let status = draft.status.map(|status| status as i64);
        let (project_id, updated_at) = match id {
            Some(id) => {
                let updated_at = tx
                    .query_row(
                        "UPDATE projects SET name = ?2, path = ?3, path_key = ?4, purpose = ?5,
                       goal = ?6, progress = ?7, next_step = ?8, links = ?9,
                       updated_at = MAX(?10, updated_at + 1), status = ?11, remaining_tasks = ?12, priority = ?13,
                       context_sources = json_remove(context_sources,
                         CASE WHEN purpose <> ?5 THEN '$.purpose' ELSE '$.__unchanged' END,
                         CASE WHEN goal <> ?6 THEN '$.goal' ELSE '$.__unchanged' END,
                         CASE WHEN progress <> ?7 THEN '$.progress' ELSE '$.__unchanged' END,
                         CASE WHEN next_step <> ?8 THEN '$.nextStep' ELSE '$.__unchanged' END)
                       WHERE id = ?1 RETURNING updated_at",
                        params![
                            id,
                            name,
                            path,
                            key,
                            draft.purpose.trim(),
                            draft.goal.trim(),
                            draft.progress.trim(),
                            draft.next_step.trim(),
                            draft.links.trim(),
                            now,
                            status,
                            tasks,
                            draft.priority.map(NonZeroU16::get)
                        ],
                        |row| row.get(0),
                    )
                    .map_err(db_error)?;
                if path_changed {
                    tx.execute("DELETE FROM observations WHERE project_id = ?1", [id])
                        .map_err(db_error)?;
                }
                (id.to_owned(), updated_at)
            }
            None => {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO projects (id, name, path, path_key, purpose, goal, progress, next_step, links, updated_at, status, remaining_tasks, priority)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![id, name, path, key, draft.purpose.trim(), draft.goal.trim(),
                            draft.progress.trim(), draft.next_step.trim(), draft.links.trim(), now, status, tasks,
                            draft.priority.map(NonZeroU16::get)],
                ).map_err(db_error)?;
                (id, now)
            }
        };
        review.save(&tx, &project_id)?;
        tx.execute("DELETE FROM scan_exclusions WHERE path_key = ?1", [&key])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        let snapshot_updated = self.publish_snapshot(&mut conn).is_ok();
        Ok(SaveReport {
            project_id,
            updated_at,
            snapshot_updated,
        })
    }

    pub fn import(&self, observations: &[Observation], scan_root: Option<&str>) -> Result<usize> {
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let current_root: Option<String> = tx
            .query_row(
                "SELECT scan_root FROM scan_settings WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if current_root.as_deref() != scan_root {
            return Err("検出範囲が変更されました。もう一度スキャンしてください。".into());
        }
        let now = Utc::now().timestamp_millis();
        let mut added = 0;
        for observation in observations {
            let id = Uuid::new_v4().to_string();
            added += tx
                .execute(
                    "INSERT INTO projects (id, name, path, path_key, updated_at)
                     SELECT ?1, ?2, ?3, ?4, ?5
                     WHERE NOT EXISTS (SELECT 1 FROM scan_exclusions WHERE path_key = ?4)
                     ON CONFLICT(path_key) DO NOTHING",
                    params![id, observation.name, observation.path, observation.key, now],
                )
                .map_err(db_error)?;
            tx.execute(
                "INSERT INTO observations (project_id, agent, last_activity)
                 SELECT id, ?2, ?3 FROM projects WHERE path_key = ?1
                 ON CONFLICT(project_id, agent) DO UPDATE SET last_activity =
                   CASE WHEN observations.last_activity IS NULL OR excluded.last_activity > observations.last_activity
                        THEN excluded.last_activity ELSE observations.last_activity END",
                params![observation.key, observation.agent, observation.last_activity],
            ).map_err(db_error)?;
        }
        tx.execute(
            "UPDATE scan_settings SET last_scan = ?1 WHERE id = 1",
            [now],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        let _ = self.publish_snapshot(&mut conn);
        Ok(added)
    }
}

fn current_snapshot(conn: &Connection) -> Result<snapshot::Snapshot> {
    let last_scan = conn
        .query_row(
            "SELECT last_scan FROM scan_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    Ok(snapshot::Snapshot::current(
        visible_projects(conn)?,
        last_scan,
    ))
}

fn visible_project(conn: &Connection, id: &str) -> Result<Project> {
    visible_projects(conn)?
        .into_iter()
        .find(|project| project.id == id)
        .ok_or_else(|| "プロジェクトが見つかりません。".into())
}

fn visible_projects(conn: &Connection) -> Result<Vec<Project>> {
    let projects = read_projects(conn)?;
    let mut resolver = discovery::FolderResolver::default();
    let wrappers = resolver.wrappers(projects.iter().map(|p| p.details.path.as_str()));
    Ok(projects
        .into_iter()
        .filter(|project| {
            resolver
                .candidate(&project.details.path)
                .is_some_and(|folder| {
                    !folder.has_own_repo
                        || !Path::new(&folder.path)
                            .parent()
                            .is_some_and(|parent| wrappers.contains(&discovery::folder_key(parent)))
                })
        })
        .collect())
}

fn read_projects(conn: &Connection) -> Result<Vec<Project>> {
    let mut query = conn
        .prepare(
            "SELECT p.id, p.name, p.path, p.purpose, p.goal, p.progress, p.next_step, p.links,
                    p.updated_at, GROUP_CONCAT(o.agent), MAX(o.last_activity), p.context_sources, p.status, p.remaining_tasks, p.priority,
                    COALESCE(r.state, '{}')
             FROM projects p LEFT JOIN observations o ON p.id = o.project_id
             LEFT JOIN project_task_reviews r ON r.project_id = p.id
             GROUP BY p.id ORDER BY p.updated_at DESC, p.name, p.id",
        )
        .map_err(db_error)?;
    let rows = query
        .query_map([], |row| {
            let mut sources: Vec<String> = row
                .get::<_, Option<String>>(9)?
                .iter()
                .flat_map(|value| value.split(',').map(str::to_owned))
                .collect();
            sources.sort();
            let mut project = Project {
                id: row.get(0)?,
                task_review: read_json(row, 15)?,
                details: ProjectDraft {
                    name: row.get(1)?,
                    path: row.get(2)?,
                    status: row
                        .get::<_, Option<usize>>(12)?
                        .map(ProjectStatus::from_index)
                        .transpose()?,
                    purpose: row.get(3)?,
                    goal: row.get(4)?,
                    progress: row.get(5)?,
                    next_step: row.get(6)?,
                    remaining_tasks: read_json(row, 13)?,
                    priority: row.get::<_, Option<u16>>(14)?.and_then(NonZeroU16::new),
                    links: row.get(7)?,
                },
                updated_at: row.get(8)?,
                sources,
                last_activity: row.get(10)?,
                context_sources: read_json(row, 11)?,
            };
            project.task_review.align(
                &project.id,
                project.updated_at,
                &project.details.remaining_tasks,
            );
            Ok(project)
        })
        .map_err(db_error)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
}

fn read_json<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<T> {
    serde_json::from_str(&row.get::<_, String>(index)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn insert_setup_command(conn: &Connection, command: &SetupCommand) -> Result<()> {
    let args = serde_json::to_string(&command.args)
        .map_err(|_| "連動コマンドの引数を保存できませんでした。")?;
    conn.execute(
        "INSERT INTO setup_commands (id, label, program, working_directory, args) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![command.id, command.label, command.program, command.working_directory, args],
    ).map_err(db_error)?;
    Ok(())
}

fn read_setup_commands(conn: &Connection) -> Result<Vec<SetupCommand>> {
    let mut query = conn
        .prepare(
            "SELECT id, label, program, working_directory, args FROM setup_commands ORDER BY rowid",
        )
        .map_err(db_error)?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(db_error)?;
    let mut commands = Vec::new();
    for row in rows {
        let (id, label, program, working_directory, args) = row.map_err(db_error)?;
        let args = serde_json::from_str(&args)
            .map_err(|_| "連動コマンドの引数を読み込めませんでした。")?;
        commands.push(SetupCommand {
            id,
            label,
            program,
            working_directory,
            args,
        });
    }
    Ok(commands)
}

fn db_error(error: rusqlite::Error) -> String {
    eprintln!("atlas-cue SQLite: {error}");
    "台帳を読み書きできませんでした。もう一度お試しください。".into()
}
