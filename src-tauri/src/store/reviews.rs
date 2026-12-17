use std::collections::{HashMap, HashSet};

use super::{db_error, read_json, visible_project, Project, RemainingTask, Result, Store};
use crate::snapshot::Timestamp;
use chrono::Utc;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// Keep the legacy remainingTasks wire format intact, including its strict field validation.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct TaskReview {
    pub active: Vec<TaskRef>,
    pub history: Vec<Completion>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
    pub candidate: Option<Evidence>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub note: String,
    #[serde(default)]
    pub links: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    pub task_id: String,
    pub task: RemainingTask,
    pub evidence: Evidence,
    pub completed_at: Timestamp,
    pub confirmed_by: String,
    pub reopened_at: Option<Timestamp>,
    position: usize,
    revision: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Approve,
    Reject,
    Undo,
    Reopen,
}

pub enum Change {
    Propose {
        task_id: String,
        evidence: Evidence,
    },
    Decide {
        action: Decision,
        task_ids: Vec<String>,
    },
}

impl TaskReview {
    // Older databases have no IDs. Readers of the same revision must see the same handles.
    pub(super) fn align(&mut self, project: &str, revision: i64, tasks: &[RemainingTask]) {
        if self
            .active
            .iter()
            .map(|r| &r.title)
            .eq(tasks.iter().map(|t| &t.title))
        {
            return;
        }
        self.active = tasks
            .iter()
            .enumerate()
            .map(|(i, task)| TaskRef {
                id: format!("{project}:{revision}:{i}"),
                title: task.title.clone(),
                candidate: None,
            })
            .collect();
    }

    pub(super) fn load(conn: &Connection, id: Option<&str>) -> Result<(Self, Vec<RemainingTask>)> {
        let Some(id) = id else {
            return Ok((Self::default(), Vec::new()));
        };
        let (mut review, revision, tasks): (Self, i64, Vec<RemainingTask>) = conn
            .query_row(
                "SELECT COALESCE(r.state,'{}'), p.updated_at, p.remaining_tasks FROM projects p
             LEFT JOIN project_task_reviews r ON p.id = r.project_id WHERE p.id = ?1",
                [id],
                |row| Ok((read_json(row, 0)?, row.get(1)?, read_json(row, 2)?)),
            )
            .map_err(db_error)?;
        review.align(id, revision, &tasks);
        Ok((review, tasks))
    }

    pub(super) fn save(&self, conn: &Connection, id: &str) -> Result<()> {
        conn.execute(
            "INSERT INTO project_task_reviews(project_id,state) VALUES (?1,?2)
             ON CONFLICT(project_id) DO UPDATE SET state=excluded.state",
            params![
                id,
                serde_json::to_string(self).map_err(|_| "完了情報を保存できません。")?
            ],
        )
        .map_err(db_error)?;
        Ok(())
    }

    fn infer_ids(&self, tasks: &[RemainingTask]) -> Vec<Option<String>> {
        // Old clients replace the whole array. Never transfer evidence between ambiguous names.
        let mut by_title = HashMap::new();
        for item in &self.active {
            by_title
                .entry(item.title.clone())
                .and_modify(|v| *v = None)
                .or_insert(Some(item.id.clone()));
        }
        let mut seen = HashSet::new();
        for task in tasks.iter() {
            if !seen.insert(task.title.clone()) {
                by_title.remove(&task.title);
            }
        }
        tasks
            .iter()
            .map(|t| by_title.remove(&t.title).flatten())
            .collect()
    }

    pub(super) fn reconcile(
        &mut self,
        tasks: &mut Vec<RemainingTask>,
        ids: Option<Vec<Option<String>>>,
        path_changed: bool,
        unchanged: bool,
    ) -> Result<()> {
        if ids
            .as_ref()
            .is_some_and(|values| values.len() != tasks.len())
        {
            return Err("タスクIDの件数が一致しません。".into());
        }
        let ids = ids.unwrap_or_else(|| {
            if unchanged {
                self.active.iter().map(|r| Some(r.id.clone())).collect()
            } else {
                self.infer_ids(tasks)
            }
        });
        let mut previous: HashMap<_, _> = self
            .active
            .drain(..)
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut entries = Vec::with_capacity(tasks.len());
        for (task, id) in tasks.drain(..).zip(ids) {
            let mut item = match id {
                Some(id) => previous
                    .remove(&id)
                    .ok_or("タスクIDが不正または重複しています。")?,
                None => TaskRef {
                    id: Uuid::new_v4().to_string(),
                    title: task.title.clone(),
                    candidate: None,
                },
            };
            if path_changed || item.title != task.title {
                item.title.clone_from(&task.title);
                item.candidate = None;
            }
            entries.push((task, item));
        }
        // Saving another field must not move an unranked task just reopened at the end.
        if !unchanged {
            entries.sort_by_key(|(t, _)| {
                (
                    t.priority.is_none(),
                    t.priority,
                    t.importance.is_none(),
                    t.importance,
                )
            });
        }
        (*tasks, self.active) = entries.into_iter().unzip();
        Ok(())
    }

    fn apply(
        &mut self,
        tasks: &mut Vec<RemainingTask>,
        change: Change,
        now: i64,
        revision: i64,
    ) -> Result<()> {
        let (action, ids) = match change {
            Change::Propose {
                task_id,
                mut evidence,
            } => {
                let item = self
                    .active
                    .iter_mut()
                    .find(|r| r.id == task_id)
                    .ok_or("対象の残タスクがありません。")?;
                if item.candidate.is_some() {
                    return Err("すでに完了候補です。".into());
                }
                evidence.note = evidence.note.trim().to_owned();
                if evidence.note.is_empty() || evidence.note.chars().count() > 1200 {
                    return Err("確認根拠を1〜1200文字で入力してください。".into());
                }
                if evidence.links.len() > 8 || evidence.links.iter().any(|s| !valid_link(s)) {
                    return Err("リンクは https:// または codex://threads/ のURLを8件まで指定してください。".into());
                }
                item.candidate = Some(evidence);
                return Ok(());
            }
            Change::Decide { action, task_ids } => (action, task_ids),
        };
        let selected: HashSet<_> = ids.iter().collect();
        if ids.is_empty() || selected.len() != ids.len() {
            return Err("対象が未選択または重複しています。".into());
        }
        let mut count = 0;
        match action {
            Decision::Approve | Decision::Reject => {
                for i in (0..self.active.len()).rev() {
                    if !selected.contains(&self.active[i].id) {
                        continue;
                    }
                    let evidence = self.active[i]
                        .candidate
                        .take()
                        .ok_or("完了候補ではありません。")?;
                    if matches!(action, Decision::Approve) {
                        self.history.push(Completion {
                            task_id: self.active.remove(i).id,
                            task: tasks.remove(i),
                            evidence,
                            position: i,
                            completed_at: Timestamp(now),
                            confirmed_by: "ローカルユーザー".into(),
                            reopened_at: None,
                            revision: now.max(revision + 1),
                        });
                    }
                    count += 1;
                }
            }
            Decision::Undo | Decision::Reopen => {
                for entry in self.history.iter_mut().rev() {
                    if entry.reopened_at.is_some() || !selected.contains(&entry.task_id) {
                        continue;
                    }
                    let undo = matches!(action, Decision::Undo);
                    if undo && entry.revision != revision {
                        return Err("直前の完了だけを取り消せます。".into());
                    }
                    let mut task = entry.task.clone();
                    let position = if undo {
                        entry.position.min(tasks.len())
                    } else {
                        task.priority = None;
                        tasks.len()
                    };
                    self.active.insert(
                        position,
                        TaskRef {
                            id: entry.task_id.clone(),
                            title: task.title.clone(),
                            candidate: undo.then(|| entry.evidence.clone()),
                        },
                    );
                    tasks.insert(position, task);
                    entry.reopened_at = Some(Timestamp(now));
                    count += 1;
                }
                if matches!(action, Decision::Undo) {
                    self.history
                        .retain(|c| c.revision != revision || !selected.contains(&c.task_id));
                }
            }
        }
        if count != ids.len() {
            return Err("対象が変更されています。最新の内容を確認してください。".into());
        }
        Ok(())
    }
}

pub fn valid_link(value: &str) -> bool {
    if value.len() > 2048 || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if let Some(thread) = value.strip_prefix("codex://threads/") {
        return Uuid::parse_str(thread).is_ok();
    }
    value.starts_with("https://")
        && tauri::Url::parse(value).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        })
}

impl Store {
    pub fn change_tasks(&self, id: &str, expected: i64, change: Change) -> Result<Project> {
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let mut project = visible_project(&tx, id)?;
        if expected != project.updated_at {
            return Err("プロジェクトが更新されました。開き直して確認してください。".into());
        }
        let now = Utc::now().timestamp_millis();
        let next = now.max(expected + 1);
        project
            .task_review
            .apply(&mut project.details.remaining_tasks, change, now, expected)?;
        project.task_review.save(&tx, id)?;
        tx.execute(
            "UPDATE projects SET remaining_tasks=?1, updated_at=?2 WHERE id=?3",
            params![
                serde_json::to_string(&project.details.remaining_tasks)
                    .map_err(|_| "残タスクを保存できません。")?,
                next,
                id
            ],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        project.updated_at = next;
        let _ = self.publish_snapshot(&mut conn);
        Ok(project)
    }
}
