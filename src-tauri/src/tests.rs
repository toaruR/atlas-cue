use std::{fs, path::Path};

use chrono::Utc;
use lens_core::{model::Agent, SourceConfig};
use serde_json::json;

use crate::{
    discovery, evidence,
    setup::{self, Selection, SetupCommand, Status, PROJECT_DIRECTORY},
    snapshot,
    store::{ProjectDraft, ProjectStatus, Store},
};

fn repository(path: &Path) {
    fs::create_dir_all(path.join(".git/objects")).unwrap();
    fs::write(path.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
}

#[test]
fn review_requires_evidence_and_atomic_human_decisions() {
    use crate::store::reviews::{Change, Decision::*, Evidence};
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("review.sqlite");
    let path = temp.path().join("repo");
    repository(&path);
    let store = Store::open(&db).unwrap();
    let id = store
        .save(
            None,
            ProjectDraft {
                name: "review".into(),
                path: path.to_string_lossy().into_owned(),
                priority: std::num::NonZeroU16::new(12),
                remaining_tasks: serde_json::from_value(json!([
                    {"title":"first","priority":2,"importance":"low"},
                    {"title":"middle","priority":9},
                    {"title":"last","importance":"high"}
                ]))
                .unwrap(),
                ..Default::default()
            },
        )
        .unwrap();
    let original = store.project(&id).unwrap();
    let ids: Vec<_> = original
        .task_review
        .active
        .iter()
        .map(|r| r.id.clone())
        .collect();
    let first = ids[0].clone();
    let last = ids[2].clone();
    let propose = |task_id: &str, note: &str, links| Change::Propose {
        task_id: task_id.to_owned(),
        evidence: Evidence {
            note: note.to_owned(),
            links,
        },
    };
    let decide = |action, task_ids| Change::Decide { action, task_ids };
    let change = |expected, change| store.change_tasks(&id, expected, change);
    for (note, links) in [
        (" 　", vec![]),
        ("ok", vec!["javascript:alert(1)".to_owned()]),
        ("ok", vec!["file:///C:/test".to_owned()]),
        ("ok", vec!["codex://other/test".to_owned()]),
    ] {
        assert!(change(original.updated_at, propose(&first, note, links)).is_err());
    }
    let one = change(
        original.updated_at,
        propose(
            &first,
            " verified ",
            vec!["https://example.com/test".into()],
        ),
    )
    .unwrap();
    assert_eq!(
        one.details.remaining_tasks,
        original.details.remaining_tasks
    );
    assert!(change(one.updated_at, propose(&first, "overwrite", vec![])).is_err());
    assert!(change(original.updated_at, decide(Approve, vec![first.clone()])).is_err());
    let both = change(one.updated_at, propose(&last, "verified", vec![])).unwrap();
    for invalid in [
        vec![],
        vec![last.clone(), last.clone()],
        ids.clone(),
        vec![last.clone(), "unknown".into()],
    ] {
        assert!(change(both.updated_at, decide(Approve, invalid)).is_err());
    }
    let selected = vec![first.clone(), last.clone()];
    let done = change(both.updated_at, decide(Approve, selected.clone())).unwrap();
    assert_eq!(done.details.priority, original.details.priority);
    assert_eq!(
        done.details.remaining_tasks,
        &original.details.remaining_tasks[1..2]
    );
    assert_eq!(done.task_review.history.len(), 2);
    assert_eq!(done.task_review.history[1].evidence.note, "verified");
    assert_eq!(
        done.task_review.history[1].task,
        original.details.remaining_tasks[0]
    );
    assert!(change(done.updated_at, decide(Approve, selected.clone())).is_err());
    let undone = change(done.updated_at, decide(Undo, selected.clone())).unwrap();
    assert!(undone.task_review.history.is_empty());
    assert_eq!(
        undone.details.remaining_tasks,
        original.details.remaining_tasks
    );
    assert!(undone.task_review.active[0].candidate.is_some());
    let rejected = change(undone.updated_at, decide(Reject, vec![last.clone()])).unwrap();
    assert!(rejected.task_review.active[2].candidate.is_none());
    let done = change(rejected.updated_at, decide(Approve, vec![first.clone()])).unwrap();
    let reader = Store::open_existing(&db).unwrap();
    let saved = reader.project(&id).unwrap();
    assert_eq!(saved.task_review.history.len(), 1);
    assert_eq!(
        saved.task_review.history[0].evidence.links,
        ["https://example.com/test"]
    );
    let reopened = reader
        .change_tasks(&id, done.updated_at, decide(Reopen, vec![first.clone()]))
        .unwrap();
    assert!(reopened.task_review.history[0].reopened_at.is_some());
    assert_eq!(reopened.task_review.active[2].id, first);
    assert!(reopened.task_review.active[2].candidate.is_none());
    assert_eq!(
        reopened.details.remaining_tasks[2].importance,
        original.details.remaining_tasks[0].importance
    );
    assert!(reopened.details.remaining_tasks[2].priority.is_none());
    assert!(change(reopened.updated_at, decide(Reopen, vec![first])).is_err());
    let snapshot = snapshot::read(&db.with_file_name(snapshot::FILE_NAME)).unwrap();
    assert_eq!(
        snapshot.projects[0].details.remaining_tasks,
        reopened.details.remaining_tasks
    );
    assert!(snapshot.projects[0].task_review.history[0]
        .reopened_at
        .is_some());
    store.delete_project(&id, reopened.updated_at).unwrap();
    let sql = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(
        sql.query_row("SELECT COUNT(*) FROM project_task_reviews", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn review_ids_follow_duplicate_tasks_in_editor_but_never_guess_on_legacy_replacement() {
    use crate::store::reviews::{Change, Evidence};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("repo");
    repository(&path);
    let store = Store::open(&temp.path().join("review.db")).unwrap();
    let id = store
        .save(
            None,
            ProjectDraft {
                name: "review".into(),
                path: path.to_string_lossy().into_owned(),
                remaining_tasks: serde_json::from_value(json!([
                    {"title":"same","importance":"high","priority":1},
                    {"title":"same","importance":"low","priority":2}
                ]))
                .unwrap(),
                ..Default::default()
            },
        )
        .unwrap();
    let p = store.project(&id).unwrap();
    let first = p.task_review.active[0].id.clone();
    let second = p.task_review.active[1].id.clone();
    let mut p = store
        .change_tasks(
            &id,
            p.updated_at,
            Change::Propose {
                task_id: first.clone(),
                evidence: Evidence {
                    note: "verified".into(),
                    links: vec![],
                },
            },
        )
        .unwrap();
    p.details.remaining_tasks[0].priority = std::num::NonZeroU16::new(3);
    store
        .save_with_task_ids(
            Some(&id),
            p.details,
            Some(p.updated_at),
            Some(vec![Some(first.clone()), Some(second)]),
        )
        .unwrap();
    let mut p = store.project(&id).unwrap();
    assert_eq!(p.task_review.active[1].id, first);
    assert!(p.task_review.active[1].candidate.is_some());
    p.details.remaining_tasks.remove(0);
    store
        .save_at_revision(Some(&id), p.details, Some(p.updated_at))
        .unwrap();
    let p = store.project(&id).unwrap();
    assert_ne!(p.task_review.active[0].id, first);
    assert!(p.task_review.active[0].candidate.is_none());
}

#[test]
fn delete_only_removes_ledger_data_and_blocks_reimport_until_manual_registration() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("ledger.sqlite");
    let folder = temp.path().join("parent");
    let nested = folder.join("child");
    repository(&folder);
    repository(&nested);
    fs::write(folder.join("main.rs"), "keep this source").unwrap();
    fs::write(nested.join("work.txt"), "unsaved work").unwrap();
    let store = Store::open(&db).unwrap();
    let mut resolver = discovery::FolderResolver::default();
    let observations = [&folder, &nested].map(|dir| {
        let repo = resolver.candidate(dir.to_str().unwrap()).unwrap();
        discovery::Observation {
            key: repo.key,
            path: repo.path,
            name: repo.name,
            agent: "codex",
            last_activity: Some(123),
        }
    });
    assert_eq!(store.import(&observations, None).unwrap(), 2);
    let parent = store
        .dashboard()
        .unwrap()
        .projects
        .into_iter()
        .find(|p| p.details.name == "parent")
        .unwrap();
    let id = parent.id;
    let mut draft = parent.details;
    draft.remaining_tasks = serde_json::from_value(json!([{"title":"作業"}])).unwrap();
    store.save(Some(&id), draft).unwrap();
    assert!(store.delete_project(&id, parent.updated_at).is_err());
    let revision = store.project(&id).unwrap().updated_at;
    store
        .append_handoff(
            &id,
            revision,
            serde_json::from_value(json!({"author":"test","summary":"記録"})).unwrap(),
        )
        .unwrap();
    store.delete_project(&id, revision).unwrap();
    assert!(store.delete_project(&id, revision).is_err());
    assert!(store.project(&id).is_err());
    let exported = snapshot::read(&db.with_file_name(snapshot::FILE_NAME)).unwrap();
    assert_eq!(exported.projects.len(), 1);
    assert_eq!(exported.projects[0].details.name, "child");
    assert_eq!(
        fs::read(folder.join("main.rs")).unwrap(),
        b"keep this source"
    );
    assert_eq!(fs::read(nested.join("work.txt")).unwrap(), b"unsaved work");
    assert_eq!(
        fs::read(folder.join(".git/HEAD")).unwrap(),
        b"ref: refs/heads/main\n"
    );
    drop(store);

    let conn = rusqlite::Connection::open(&db).unwrap();
    for query in [
        "SELECT COUNT(*) FROM projects WHERE id = ?1",
        "SELECT COUNT(*) FROM observations WHERE project_id = ?1",
        "SELECT COUNT(*) FROM project_handoffs WHERE project_id = ?1",
    ] {
        assert_eq!(
            conn.query_row(query, [&id], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    let store = Store::open_existing(&db).unwrap();
    assert_eq!(store.import(&observations, None).unwrap(), 0);
    assert_eq!(store.dashboard().unwrap().projects.len(), 1);
    let new_id = store
        .save(
            None,
            ProjectDraft {
                name: "新しい案件".into(),
                path: observations[0].path.clone(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_ne!(id, new_id);
    assert!(store
        .project(&new_id)
        .unwrap()
        .details
        .remaining_tasks
        .is_empty());
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM scan_exclusions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(store.import(&observations, None).unwrap(), 0);
    assert_eq!(store.project(&new_id).unwrap().sources, ["codex"]);
}

#[test]
fn remaining_tasks_survive_migration_and_reopen_in_stable_priority_order() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("ledger.sqlite");
    let folder = temp.path().join("project");
    repository(&folder);
    let store = Store::open(&db).unwrap();
    let draft = ProjectDraft {
        name: "案件".into(),
        priority: std::num::NonZeroU16::new(7),
        path: folder.to_string_lossy().into_owned(),
        progress: "以前の記録".into(),
        remaining_tasks: serde_json::from_value(json!([
            {"title":"順位なし","importance":"high"},
            {"title":"重要度なし","priority":1},
            {"title":"同順位A","priority":1,"importance":"medium"},
            {"title":"高","priority":1,"importance":"high"},
            {"title":"同順位B","priority":1,"importance":"medium"},
            {"title":"最後の順位","priority":65535}
        ]))
        .unwrap(),
        ..Default::default()
    };
    let id = store.save(None, draft).unwrap();
    drop(store);
    let store = Store::open_existing(&db).unwrap();
    let details = store.project(&id).unwrap().details;
    assert_eq!(details.priority.unwrap().get(), 7);
    let tasks = details.remaining_tasks;
    assert_eq!(
        tasks
            .iter()
            .map(|task| task.title.as_str())
            .collect::<Vec<_>>(),
        [
            "高",
            "同順位A",
            "同順位B",
            "重要度なし",
            "最後の順位",
            "順位なし"
        ]
    );
    drop(store);

    // Simulate a v4 ledger with tasks and the old two-agent constraint.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "ALTER TABLE projects DROP COLUMN priority;
         DROP TABLE observations;
         CREATE TABLE observations (
           project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
           agent TEXT NOT NULL CHECK(agent IN ('codex','claude')), last_activity INTEGER,
           PRIMARY KEY(project_id, agent)
         );
         INSERT INTO observations SELECT id, 'codex', 42 FROM projects;
         PRAGMA user_version = 4;",
    )
    .unwrap();
    drop(conn);
    let store = Store::open_existing(&db).unwrap();
    let migrated = store.project(&id).unwrap();
    assert_eq!(migrated.sources, ["codex"]);
    assert_eq!(migrated.last_activity, Some(42));
    assert_eq!(migrated.details.progress, "以前の記録");
    assert_eq!(migrated.details.remaining_tasks.len(), 6);
    assert!(migrated.details.priority.is_none());
}

#[test]
fn discovery_groups_known_wrapper_repositories_and_ignores_deeper_or_unversioned_folders() {
    let temp = tempfile::tempdir().unwrap();
    let wrapper = temp.path().join("project");
    let frontend = wrapper.join("frontend");
    let backend = wrapper.join("backend");
    repository(&frontend);
    repository(&backend);
    let nested = frontend.join("src");
    fs::create_dir(&nested).unwrap();
    let loose = temp.path().join("single chat");
    fs::create_dir_all(loose.join("work")).unwrap();
    let deep = temp.path().join("has only a deeper repo");
    repository(&deep.join("packages/tools"));
    let unrelated = temp.path().join("other");
    repository(&unrelated);
    let codex = temp.path().join("codex");
    fs::create_dir(&codex).unwrap();
    let timestamp = Utc::now().to_rfc3339();
    for (index, cwd) in [&wrapper, &nested, &backend, &loose, &deep, &unrelated]
        .into_iter()
        .enumerate()
    {
        let entry = json!({"timestamp": timestamp, "type": "session_meta", "payload": {
            "id": format!("sample-{index}"), "cwd": cwd, "timestamp": timestamp, "source": "cli"
        }});
        fs::write(
            codex.join(format!("rollout-{index}.jsonl")),
            format!("{entry}\n"),
        )
        .unwrap();
    }
    let sources = || {
        vec![SourceConfig {
            id: "codex-local".into(),
            agent: Agent::Codex,
            root: codex.clone(),
        }]
    };
    let found = discovery::scan(sources(), None, &[]);
    assert_eq!(
        found
            .observations
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["other", "project"]
    );

    let store = Store::open(&temp.path().join("ledger.sqlite")).unwrap();
    let created = setup::create(
        &store,
        ProjectDraft {
            name: "プロジェクト".into(),
            path: wrapper.to_string_lossy().into_owned(),
            ..Default::default()
        },
        Selection {
            initialize_git: true,
            command_ids: vec![],
        },
    )
    .unwrap();
    assert_eq!(created.steps[0].status, Status::AlreadyPresent);
    assert!(!wrapper.join(".git").exists());
    assert_eq!(store.import(&found.observations, None).unwrap(), 1);
    fs::remove_file(codex.join("rollout-0.jsonl")).unwrap();
    let found = discovery::scan(sources(), None, &store.registered_paths().unwrap());
    assert_eq!(
        found
            .observations
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["other", "project"]
    );
    assert_eq!(store.import(&found.observations, None).unwrap(), 0);

    let db = rusqlite::Connection::open(temp.path().join("ledger.sqlite")).unwrap();
    db.execute(
        "INSERT INTO projects (id, name, path, purpose, updated_at) VALUES ('legacy', '単発', ?1, '保存済みメモ', 1)",
        [loose.to_string_lossy().as_ref()],
    ).unwrap();
    let memo: String = db
        .query_row(
            "SELECT purpose FROM projects WHERE id = 'legacy'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(memo, "保存済みメモ");
    assert_eq!(store.dashboard().unwrap().projects.len(), 2);
    let path = store.export_projects().unwrap();
    assert_eq!(snapshot::read(Path::new(&path)).unwrap().projects.len(), 2);
    for status in [
        ProjectStatus::NotStarted,
        ProjectStatus::InProgress,
        ProjectStatus::Waiting,
        ProjectStatus::OnHold,
        ProjectStatus::Completed,
    ] {
        let mut project = store.project(&created.project_id).unwrap().details;
        project.status = Some(status);
        store.save(Some(&created.project_id), project).unwrap();
        let project = snapshot::read(Path::new(&path))
            .unwrap()
            .projects
            .into_iter()
            .find(|entry| entry.id == created.project_id)
            .unwrap();
        assert_eq!(project.details.status, Some(status));
    }
}

#[test]
fn gitlinks_are_excluded_and_linked_worktrees_are_eligible() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("parent");
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        let result = setup::git_command(&root).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    git(&["init"]);
    let submodule = root.join("sub");
    repository(&submodule);
    git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        "160000,1111111111111111111111111111111111111111,sub",
    ]);
    let separate = root.join("independent");
    repository(&separate);
    let worktrees = temp.path().join("checkout");
    let linked = worktrees.join("linked");
    fs::create_dir_all(&linked).unwrap();
    let worktree_gitdir = root.join(".git/worktrees/linked");
    fs::create_dir_all(&worktree_gitdir).unwrap();
    fs::write(worktree_gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(worktree_gitdir.join("commondir"), "../..\n").unwrap();
    fs::write(
        linked.join(".git"),
        "gitdir: ../../parent/.git/worktrees/linked\n",
    )
    .unwrap();

    let mut resolver = discovery::FolderResolver::default();
    assert!(resolver.candidate(submodule.to_str().unwrap()).is_none());
    assert!(
        resolver
            .candidate(separate.to_str().unwrap())
            .unwrap()
            .has_own_repo
    );
    assert!(
        resolver
            .candidate(linked.to_str().unwrap())
            .unwrap()
            .has_own_repo
    );
    assert!(
        !resolver
            .candidate(worktrees.to_str().unwrap())
            .unwrap()
            .has_own_repo
    );
    let enclosing = resolver
        .working_folder(submodule.to_str().unwrap(), &Default::default())
        .unwrap();
    assert_eq!(enclosing.name, "parent");
}

#[cfg(windows)]
#[test]
#[ignore = "Set ATLAS_CUE_TEST_WSL_REPO to an existing WSL repo nested in another repo"]
fn wsl_repositories_are_distinct_in_registration_scan_and_export() {
    let child = std::env::var("ATLAS_CUE_TEST_WSL_REPO").unwrap();
    let parent = Path::new(&child).parent().unwrap().to_str().unwrap();
    assert!(parent.starts_with(r"\\wsl.localhost\"));
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("ledger.sqlite")).unwrap();
    let sessions = temp.path().join("sessions");
    fs::create_dir(&sessions).unwrap();
    let alias = child.replacen("wsl.localhost", "wsl$", 1);
    let timestamp = Utc::now().to_rfc3339();
    for (name, path) in [("parent", parent), ("child", &alias)] {
        let draft = ProjectDraft {
            name: name.into(),
            path: path.into(),
            ..Default::default()
        };
        setup::create(
            &store,
            draft,
            Selection {
                initialize_git: false,
                command_ids: vec![],
            },
        )
        .unwrap();
        let entry = json!({"timestamp":timestamp, "type":"session_meta", "payload":{
            "id": name, "cwd": path, "timestamp":timestamp, "source":"cli"
        }});
        fs::write(
            sessions.join(format!("rollout-{name}.jsonl")),
            format!("{entry}\n"),
        )
        .unwrap();
    }
    store.set_scan_root(parent).unwrap();
    let root = store.scan_root().unwrap();
    let found = discovery::scan(
        vec![SourceConfig {
            id: "codex-local".into(),
            agent: Agent::Codex,
            root: sessions,
        }],
        root.as_deref().map(Path::new),
        &store.registered_paths().unwrap(),
    );
    assert_eq!(found.observations.len(), 2);
    assert_eq!(
        store.import(&found.observations, root.as_deref()).unwrap(),
        0
    );
    assert_eq!(store.dashboard().unwrap().projects.len(), 2);
    let export = snapshot::read(Path::new(&store.export_projects().unwrap())).unwrap();
    assert_eq!(export.projects.len(), 2);
    for path in [parent, &child] {
        assert!(export
            .projects
            .iter()
            .any(|p| p.details.path == path && p.sources == ["codex"]));
    }
}

fn cursor_sessions(root: &Path, project: &Path) {
    let db = rusqlite::Connection::open(root.join("state.vscdb")).unwrap();
    db.execute_batch(
        "CREATE TABLE composerHeaders (composerId TEXT PRIMARY KEY, value TEXT,
         createdAt INTEGER, lastUpdatedAt INTEGER, isSubagent INTEGER, isArchived INTEGER);
         CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT);",
    )
    .unwrap();
    let now = Utc::now().timestamp_millis();
    for (id, time, subagent) in [
        ("main", now, false),
        ("child", now, true),
        ("old", 1, false),
    ] {
        let header = json!({"workspaceIdentifier":{"uri":{"scheme":"file","fsPath":project}}});
        db.execute(
            "INSERT INTO composerHeaders VALUES (?1,?2,?3,?3,?4,0)",
            rusqlite::params![id, header.to_string(), time, subagent],
        )
        .unwrap();
        let composer =
            json!({"status":"completed","fullConversationHeadersOnly":[{"type":1,"bubbleId":"b"}]});
        let bubble = json!({"text": format!("CURSOR_SENTINEL_{id}")});
        db.execute(
            "INSERT INTO cursorDiskKV VALUES (?1,?2),(?3,?4)",
            rusqlite::params![
                format!("composerData:{id}"),
                composer.to_string(),
                format!("bubbleId:{id}:b"),
                bubble.to_string()
            ],
        )
        .unwrap();
    }
}

fn antigravity_session(root: &Path, project: &Path) {
    // Protobuf length-delimited fields for the workspace URI and the user message.
    fn field(tag: &[u8], bytes: &[u8]) -> Vec<u8> {
        let mut data = tag.to_vec();
        let mut len = bytes.len();
        while len >= 128 {
            data.push((len as u8) | 128);
            len >>= 7;
        }
        data.push(len as u8);
        data.extend(bytes);
        data
    }
    let db = rusqlite::Connection::open(root.join("sample.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE trajectory_metadata_blob (data BLOB);
         CREATE TABLE steps (idx INTEGER, step_type INTEGER, status INTEGER, metadata BLOB, step_payload BLOB);"
    ).unwrap();
    let path = project
        .to_string_lossy()
        .replace('\\', "/")
        .replace(' ', "%20");
    let uri = format!("file:///{}", path.trim_start_matches('/'));
    db.execute(
        "INSERT INTO trajectory_metadata_blob VALUES (?1)",
        [field(&[0x3a], uri.as_bytes())],
    )
    .unwrap();
    let prompt = field(&[0x9a, 0x01], &field(&[0x12], b"AGY_SENTINEL"));
    db.execute("INSERT INTO steps VALUES (0,14,3,NULL,?1)", [prompt])
        .unwrap();
}

#[test]
fn claude_app_project_threads_give_request_reply_and_name() {
    let data = tempfile::tempdir().unwrap();
    let project = data.path().join("project");
    let cloud_only = data.path().join("cloud-only");
    let claude = data.path().join("claude");
    let app = data.path().join("Claude");
    let spaces = app.join("local-agent-mode-sessions/org/acct");
    let names = app.join("claude-code-sessions/org/acct");
    for path in [&claude, &spaces, &names] {
        fs::create_dir_all(path).unwrap();
    }
    repository(&project);
    repository(&cloud_only);
    let timestamp = Utc::now().to_rfc3339();
    let lines = [
        json!({"timestamp": timestamp, "type": "user", "sessionId": "thread", "cwd": project,
            "message": {"role": "user", "content":
                "<wake reason=\"mention\"><message from=\"human\" id=\"m\">THREAD_REQUEST</message></wake>"}}),
        json!({"timestamp": timestamp, "type": "assistant", "sessionId": "thread",
            "message": {"role": "assistant", "stop_reason": "tool_use", "content": [
                {"type": "tool_use", "id": "t", "name": "mcp__hearthbot__post_message",
                    "input": {"text": "THREAD_REPLY"}}]}}),
    ];
    fs::write(
        claude.join("thread.jsonl"),
        lines.map(|line| format!("{line}\n")).concat(),
    )
    .unwrap();
    fs::write(
        names.join("local_1.json"),
        json!({"cliSessionId": "thread", "title": "THREAD_NAME",
            "remoteControlSpawn": {"projectThreadChild": true}})
        .to_string(),
    )
    .unwrap();
    fs::write(
        spaces.join("remote-session-spaces.json"),
        json!({"entries": [{"sessionId": "session_cloud", "folders": [cloud_only]}]}).to_string(),
    )
    .unwrap();
    let sources = || {
        [
            ("claude-local", claude.clone()),
            ("claude-app-remote", app.join("local-agent-mode-sessions")),
        ]
        .map(|(id, root)| SourceConfig {
            id: id.into(),
            agent: Agent::ClaudeCode,
            root,
        })
        .to_vec()
    };

    // A cloud session has no local transcript, so it does not register its folder.
    let found = discovery::scan(sources(), None, &[]);
    assert_eq!(found.observations.len(), 1);
    assert_eq!(found.observations[0].name, "project");

    let store = Store::open(&data.path().join("test.sqlite")).unwrap();
    store.import(&found.observations, None).unwrap();
    let registered = store.dashboard().unwrap().projects.pop().unwrap();
    let evidence = evidence::collect(
        store.project(&registered.id).unwrap(),
        &mut discovery::recent_engine(sources()),
        false,
    );
    let session = &serde_json::to_value(&evidence).unwrap()["sessions"][0];
    assert_eq!(session["title"], "THREAD_NAME");
    assert_eq!(session["lastUserMessage"], "THREAD_REQUEST");
    assert_eq!(session["lastAssistantMessage"], "THREAD_REPLY");
}

#[test]
fn four_providers_enrich_one_durable_project() {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("workspace");
    let project = workspace.join("sample project");
    let nested = project.join("src");
    let codex = data.path().join("codex");
    let claude = data.path().join("claude");
    let cursor = data.path().join("cursor");
    let agy = data.path().join("agy #1");
    for path in [&nested, &codex, &claude, &cursor, &agy] {
        fs::create_dir_all(path).unwrap();
    }
    repository(&project);
    cursor_sessions(&cursor, &project);
    antigravity_session(&agy, &nested);
    let timestamp = Utc::now().to_rfc3339();
    fs::write(
        codex.join("rollout-sample.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp": timestamp, "type": "session_meta", "payload": {
                "id": "codex-sample", "cwd": nested, "timestamp": timestamp, "source": "cli"
            }})
        ),
    )
    .unwrap();
    fs::write(
        claude.join("claude-sample.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp": timestamp, "type": "user", "sessionId": "claude-sample",
            "cwd": project, "message": {"role": "user", "content": "PROVIDER_TRANSCRIPT_SENTINEL"}})
        ),
    )
    .unwrap();
    fs::write(
        claude.join("other.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp": timestamp, "type": "user", "sessionId": "other",
            "cwd": claude, "message": {"role": "user", "content": "UNRELATED_SESSION_SENTINEL"}})
        ),
    )
    .unwrap();
    let sources = || {
        vec![
            SourceConfig {
                id: "codex-local".into(),
                agent: Agent::Codex,
                root: codex.clone(),
            },
            SourceConfig {
                id: "claude-local".into(),
                agent: Agent::ClaudeCode,
                root: claude.clone(),
            },
            SourceConfig {
                id: "cursor-local".into(),
                agent: Agent::Cursor,
                root: cursor.clone(),
            },
            SourceConfig {
                id: "agy-local".into(),
                agent: Agent::Antigravity,
                root: agy.clone(),
            },
            SourceConfig {
                id: "agy-ide".into(),
                agent: Agent::Antigravity,
                root: data.path().join("missing"),
            },
        ]
    };
    let db = data.path().join("test.sqlite");
    let snapshot_path = db.with_file_name(snapshot::FILE_NAME);
    let store = Store::open(&db).unwrap();
    assert!(snapshot::read(&snapshot_path).unwrap().projects.is_empty());
    let empty_export: serde_json::Value =
        serde_json::from_slice(&fs::read(&snapshot_path).unwrap()).unwrap();
    assert_eq!(
        empty_export["statusDefinitions"]["values"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    store.set_scan_root(workspace.to_str().unwrap()).unwrap();
    let root = store.scan_root().unwrap().unwrap();
    let found = discovery::scan(sources(), Some(Path::new(&root)), &[]);
    assert_eq!(found.observations.len(), 4);
    assert_eq!(found.unavailable_sources, 0);
    assert_eq!(
        discovery::scan(sources(), Some(&claude), &[])
            .observations
            .len(),
        0
    );
    assert_eq!(store.import(&found.observations, Some(&root)).unwrap(), 1);
    let initial = store.dashboard().unwrap().projects.pop().unwrap();
    let id = initial.id;
    assert_eq!(initial.sources, ["agy", "claude", "codex", "cursor"]);
    assert!(initial.last_activity.is_some());
    let exported = snapshot::read(&snapshot_path)
        .unwrap()
        .projects
        .pop()
        .unwrap();
    assert_eq!(exported.id, id);
    assert_eq!(exported.sources, initial.sources);
    assert_eq!(
        exported.last_activity.map(|time| time.0),
        initial.last_activity
    );
    assert_eq!(initial.details.status, None);
    let evidence = evidence::collect(
        store.project(&id).unwrap(),
        &mut discovery::recent_engine(sources()),
        false,
    );
    let evidence = serde_json::to_string(&evidence).unwrap();
    assert!(evidence.contains("PROVIDER_TRANSCRIPT_SENTINEL"));
    assert!(evidence.contains("AGY_SENTINEL"));
    assert!(evidence.contains("CURSOR_SENTINEL_main"));
    assert!(!evidence.contains("CURSOR_SENTINEL_child"));
    assert!(!evidence.contains("CURSOR_SENTINEL_old"));
    assert!(!evidence.contains("UNRELATED_SESSION_SENTINEL"));
    assert!(!fs::read_to_string(&snapshot_path)
        .unwrap()
        .contains("PROVIDER_TRANSCRIPT_SENTINEL"));
    let manual = ProjectDraft {
        name: "名前を変更".into(),
        priority: std::num::NonZeroU16::new(3),
        purpose: "目的を記録".into(),
        status: Some(ProjectStatus::InProgress),
        ..initial.details
    };
    assert!(store.save(None, manual.clone()).is_err());
    store.save(Some(&id), manual).unwrap();
    assert!(store
        .save(
            None,
            ProjectDraft {
                name: "フォルダーなし".into(),
                ..Default::default()
            },
        )
        .is_err());
    assert_eq!(store.import(&found.observations, Some(&root)).unwrap(), 0);
    assert_eq!(store.import(&[], Some(&root)).unwrap(), 0);

    drop(store);
    fs::remove_file(&snapshot_path).unwrap();
    fs::rename(&project, workspace.join("renamed")).unwrap();
    let store = Store::open(&db).unwrap();
    assert!(store.dashboard().unwrap().projects.is_empty());
    assert!(snapshot::read(&snapshot_path).unwrap().projects.is_empty());
    fs::rename(workspace.join("renamed"), &project).unwrap();
    store.export_projects().unwrap();
    let saved = store.dashboard().unwrap();
    assert_eq!(saved.projects.len(), 1);
    let contents = fs::read_to_string(&snapshot_path).unwrap();
    assert!(contents.contains("目的を記録"));
    assert!(!contents.contains("SENTINEL"));
    let imported = saved.projects.iter().find(|entry| entry.id == id).unwrap();
    assert_eq!(imported.details.name, "名前を変更");
    assert_eq!(imported.details.purpose, "目的を記録");
    assert_eq!(imported.sources, ["agy", "claude", "codex", "cursor"]);
    assert_eq!(imported.details.priority.unwrap().get(), 3);
    assert!(!serde_json::to_string(&saved)
        .unwrap()
        .contains("PROVIDER_TRANSCRIPT_SENTINEL"));
    store
        .save(
            Some(&id),
            ProjectDraft {
                progress: "更新".into(),
                ..imported.details.clone()
            },
        )
        .unwrap();
    let document = snapshot::read(&snapshot_path).unwrap();
    let edited = document
        .projects
        .iter()
        .find(|project| project.id == id)
        .unwrap();
    assert_eq!(edited.details.progress, "更新");
    assert_eq!(edited.details.status, Some(ProjectStatus::InProgress));
}

#[test]
fn failed_export_keeps_the_save_and_recovers_on_the_next_update() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("ledger.sqlite");
    let path = db.with_file_name(snapshot::FILE_NAME);
    let folder = temp.path().join("project");
    repository(&folder);
    fs::create_dir(&path).unwrap();
    let store = Store::open(&db).unwrap();
    assert!(store.dashboard().unwrap().export_failed);
    let id = store
        .save(
            None,
            ProjectDraft {
                name: "保存済み".into(),
                path: folder.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .unwrap();
    let dashboard = store.dashboard().unwrap();
    assert_eq!(dashboard.projects[0].id, id);
    assert!(dashboard.export_failed);

    fs::remove_dir(&path).unwrap();
    store
        .save(
            Some(&id),
            ProjectDraft {
                name: "再書き出し済み".into(),
                path: folder.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!store.dashboard().unwrap().export_failed);
    assert_eq!(
        snapshot::read(&path).unwrap().projects[0].details.name,
        "再書き出し済み"
    );
}

#[cfg(windows)]
#[test]
fn snapshot_locked_by_a_reader_survives_until_a_successful_retry() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("ledger.sqlite");
    let path = db.with_file_name(snapshot::FILE_NAME);
    let folder = temp.path().join("project");
    repository(&folder);
    let store = Store::open(&db).unwrap();
    let original = fs::read(&path).unwrap();
    // Simulate a file consumer that permits other reads but denies replacement.
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let id = store
        .save(
            None,
            ProjectDraft {
                name: "保存済み".into(),
                path: folder.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(store.dashboard().unwrap().export_failed);

    drop(reader);
    assert_eq!(Path::new(&store.export_projects().unwrap()), path.as_path());
    assert!(!store.dashboard().unwrap().export_failed);
    assert_eq!(snapshot::read(&path).unwrap().projects[0].id, id);
}

#[test]
fn selected_setup_initializes_git_then_runs_saved_arguments_and_retries_only_unfinished() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("test project & resources");
    let working = temp.path().join("configured working directory");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&working).unwrap();
    let target = folder.to_str().unwrap();
    let working_dir = discovery::canonical_directory(&working).unwrap();
    let store = Store::open(&temp.path().join("setup.sqlite")).unwrap();

    let first = SetupCommand {
        id: "10000000-0000-4000-8000-000000000001".into(),
        label: "最初の処理".into(),
        program: "python".into(),
        working_directory: working_dir.clone(),
        args: vec![
            "-c".into(),
            "import sys; from pathlib import Path; p=Path(sys.argv[1]); assert (p/'.git'/'HEAD').is_file(); assert not (p/'once').exists(); (p/'once').write_text(str(Path.cwd()))".into(),
            PROJECT_DIRECTORY.into(),
        ],
    };
    let mut second = SetupCommand {
        id: "10000000-0000-4000-8000-000000000002".into(),
        label: "再試行する処理".into(),
        program: "python".into(),
        working_directory: String::new(),
        args: vec![
            "-c".into(),
            "print('expected failure'); raise SystemExit(7)".into(),
        ],
    };
    let third = SetupCommand {
        id: "10000000-0000-4000-8000-000000000003".into(),
        label: "最後の処理".into(),
        program: "python".into(),
        working_directory: String::new(),
        args: vec![
            "-c".into(),
            "from pathlib import Path; assert Path('retry').is_file(); Path('done').touch()".into(),
        ],
    };
    let unchecked = SetupCommand {
        id: "10000000-0000-4000-8000-000000000004".into(),
        label: "未選択".into(),
        program: "python".into(),
        working_directory: String::new(),
        args: vec![
            "-c".into(),
            "from pathlib import Path; Path('unchecked').touch()".into(),
        ],
    };
    store
        .set_setup_commands(vec![
            first.clone(),
            second.clone(),
            third.clone(),
            unchecked,
        ])
        .unwrap();
    let draft = ProjectDraft {
        name: "初期化を検証".into(),
        path: target.into(),
        ..Default::default()
    };
    let created = setup::create(
        &store,
        draft.clone(),
        Selection {
            initialize_git: true,
            command_ids: vec![third.id.clone(), second.id.clone(), first.id.clone()],
        },
    )
    .unwrap();
    assert_eq!(
        created
            .steps
            .iter()
            .map(|step| step.status)
            .collect::<Vec<_>>(),
        [
            Status::Succeeded,
            Status::Succeeded,
            Status::Failed,
            Status::Pending
        ],
        "{:?}",
        created.steps
    );
    assert_eq!(
        fs::read_to_string(folder.join("once")).unwrap(),
        working_dir
    );
    assert!(!folder.join("done").exists());
    assert!(!folder.join("unchecked").exists());
    assert!(created.steps[2]
        .detail
        .as_ref()
        .unwrap()
        .contains("終了コード 7"));
    assert!(created.steps[2]
        .detail
        .as_ref()
        .unwrap()
        .contains("expected failure"));
    assert_eq!(store.dashboard().unwrap().projects.len(), 1);

    second.args[1] = "from pathlib import Path; Path('retry').touch()".into();
    store
        .set_setup_commands(vec![first.clone(), second.clone(), third.clone()])
        .unwrap();
    let retried = setup::retry(
        &store,
        &created.project_id,
        target,
        Selection {
            initialize_git: false,
            command_ids: vec![second.id.clone(), third.id.clone()],
        },
    )
    .unwrap();
    assert_eq!(
        retried.iter().map(|step| step.status).collect::<Vec<_>>(),
        [Status::Succeeded, Status::Succeeded],
        "{retried:?}"
    );
    assert!(folder.join("done").exists());

    let existing = setup::retry(
        &store,
        &created.project_id,
        target,
        Selection {
            initialize_git: true,
            command_ids: vec![],
        },
    )
    .unwrap();
    assert_eq!(existing[0].status, Status::AlreadyPresent);
    assert!(setup::create(
        &store,
        draft,
        Selection {
            initialize_git: false,
            command_ids: vec![first.id],
        }
    )
    .is_err());

    let nested = folder.join("subfolder");
    fs::create_dir(&nested).unwrap();
    let skip_nested = setup::retry(
        &store,
        &created.project_id,
        nested.to_str().unwrap(),
        Selection {
            initialize_git: true,
            command_ids: vec![],
        },
    )
    .unwrap();
    assert_eq!(skip_nested[0].status, Status::AlreadyPresent);
    assert!(!nested.join(".git").exists());

    store.set_setup_commands(vec![]).unwrap();
    drop(store);
    let reopened = Store::open(&temp.path().join("setup.sqlite")).unwrap();
    assert!(reopened.setup_commands().unwrap().is_empty());
    assert_eq!(
        reopened.dashboard().unwrap().projects[0].id,
        created.project_id
    );
}
