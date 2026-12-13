use std::{path::Path, sync::Mutex};

use chrono::Utc;
use lens_core::project::ProjectResolver;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::discovery::{self, Observation};
use crate::setup::{SetupCommand, KIT_DIRECTORY};

pub(crate) type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectDraft {
    pub name: String,
    pub path: String,
    pub purpose: String,
    pub goal: String,
    pub progress: String,
    pub next_step: String,
    pub links: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    #[serde(flatten)]
    pub details: ProjectDraft,
    pub sources: Vec<String>,
    pub updated_at: i64,
    pub last_activity: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub projects: Vec<Project>,
    pub setup_commands: Vec<SetupCommand>,
    pub scan_root: Option<String>,
    pub last_scan: Option<i64>,
    pub lookback_days: u64,
}

pub struct Store(Mutex<Connection>);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path).map_err(db_error)?;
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
        if version == 0 {
            if cfg!(windows) && Path::new(KIT_DIRECTORY).join("install_kit.py").is_file() {
                insert_setup_command(&tx, &SetupCommand::example())?;
            }
            tx.pragma_update(None, "user_version", 1)
                .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        Ok(Self(Mutex::new(conn)))
    }

    fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.0
            .lock()
            .map_err(|_| "台帳を開けませんでした。".to_owned())
    }

    pub fn dashboard(&self) -> Result<Dashboard> {
        let conn = self.connection()?;
        let mut query = conn
            .prepare(
                "SELECT p.id, p.name, p.path, p.purpose, p.goal, p.progress, p.next_step, p.links,
                    p.updated_at, GROUP_CONCAT(o.agent), MAX(o.last_activity)
             FROM projects p LEFT JOIN observations o ON p.id = o.project_id
             GROUP BY p.id ORDER BY p.updated_at DESC, p.name, p.id",
            )
            .map_err(db_error)?;
        let projects = query
            .query_map([], |row| {
                let mut sources: Vec<String> = row
                    .get::<_, Option<String>>(9)?
                    .iter()
                    .flat_map(|value| value.split(',').map(str::to_owned))
                    .collect();
                sources.sort();
                Ok(Project {
                    id: row.get(0)?,
                    details: ProjectDraft {
                        name: row.get(1)?,
                        path: row.get(2)?,
                        purpose: row.get(3)?,
                        goal: row.get(4)?,
                        progress: row.get(5)?,
                        next_step: row.get(6)?,
                        links: row.get(7)?,
                    },
                    updated_at: row.get(8)?,
                    sources,
                    last_activity: row.get(10)?,
                })
            })
            .map_err(db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)?;
        let (scan_root, last_scan) = conn
            .query_row(
                "SELECT scan_root, last_scan FROM scan_settings WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(db_error)?;
        Ok(Dashboard {
            projects,
            setup_commands: read_setup_commands(&conn)?,
            scan_root,
            last_scan,
            lookback_days: discovery::LOOKBACK_DAYS,
        })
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
        let (key, _, _) = discovery::folder(path, &mut ProjectResolver::default())
            .ok_or("追加フォルダーが見つかりません。")?;
        let exists: bool = self
            .connection()?
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1 AND path_key = ?2)",
                params![id, key],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if exists {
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
        let name = draft.name.trim();
        if name.is_empty() {
            return Err("プロジェクト名を入力してください。".into());
        }
        let path = draft.path.trim();
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let existing: Option<(String, Option<String>)> = match id {
            Some(id) => Some(
                tx.query_row(
                    "SELECT path, path_key FROM projects WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(db_error)?
                .ok_or("プロジェクトが見つかりません。")?,
            ),
            None => None,
        };
        let (path, key) = if let Some((stored_path, stored_key)) =
            existing.as_ref().filter(|(p, _)| p == path)
        {
            (stored_path.clone(), stored_key.clone())
        } else if path.is_empty() {
            (String::new(), None)
        } else {
            let (key, path, _) = discovery::folder(path, &mut ProjectResolver::default())
                .ok_or("保存するフォルダーには実在するフォルダーの絶対パスを指定してください。")?;
            (path, Some(key))
        };

        if let Some(key) = &key {
            let owner: Option<String> = tx
                .query_row(
                    "SELECT id FROM projects WHERE path_key = ?1",
                    [key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db_error)?;
            if owner.as_deref().is_some_and(|owner| Some(owner) != id) {
                return Err(
                    "このフォルダーは登録済みです。一覧から該当プロジェクトを編集できます。".into(),
                );
            }
        }
        let now = Utc::now().timestamp_millis();
        let id = match id {
            Some(id) => {
                tx.execute(
                    "UPDATE projects SET name = ?2, path = ?3, path_key = ?4, purpose = ?5,
                       goal = ?6, progress = ?7, next_step = ?8, links = ?9, updated_at = ?10 WHERE id = ?1",
                    params![id, name, path, key, draft.purpose.trim(), draft.goal.trim(),
                            draft.progress.trim(), draft.next_step.trim(), draft.links.trim(), now],
                ).map_err(db_error)?;
                if existing.and_then(|(_, key)| key) != key {
                    tx.execute("DELETE FROM observations WHERE project_id = ?1", [id])
                        .map_err(db_error)?;
                }
                id.to_owned()
            }
            None => {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO projects (id, name, path, path_key, purpose, goal, progress, next_step, links, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![id, name, path, key, draft.purpose.trim(), draft.goal.trim(),
                            draft.progress.trim(), draft.next_step.trim(), draft.links.trim(), now],
                ).map_err(db_error)?;
                id
            }
        };
        tx.commit().map_err(db_error)?;
        Ok(id)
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
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(path_key) DO NOTHING",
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
        Ok(added)
    }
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
