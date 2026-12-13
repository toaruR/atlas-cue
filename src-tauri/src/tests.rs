use std::{fs, path::Path};

use chrono::Utc;
use lens_core::{model::Agent, SourceConfig};
use serde_json::json;

use crate::{
    discovery,
    setup::{self, Selection, SetupCommand, Status, PROJECT_DIRECTORY},
    store::{ProjectDraft, Store},
};

#[test]
fn both_providers_enrich_one_durable_project() {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("workspace");
    let project = workspace.join("sample");
    let nested = project.join("src");
    let codex = data.path().join("codex");
    let claude = data.path().join("claude");
    for path in [
        project.join(".git"),
        nested.clone(),
        codex.clone(),
        claude.clone(),
    ] {
        fs::create_dir_all(path).unwrap();
    }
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
        ]
    };
    let db = data.path().join("test.sqlite");
    let store = Store::open(&db).unwrap();
    store.set_scan_root(workspace.to_str().unwrap()).unwrap();
    let root = store.scan_root().unwrap().unwrap();
    let found = discovery::scan(sources(), Some(Path::new(&root)));
    assert_eq!(found.observations.len(), 2);
    assert!(discovery::scan(sources(), Some(&claude))
        .observations
        .is_empty());
    assert_eq!(store.import(&found.observations, Some(&root)).unwrap(), 1);
    let initial = store.dashboard().unwrap().projects.pop().unwrap();
    let id = initial.id;
    assert_eq!(initial.sources, ["claude", "codex"]);
    assert!(initial.last_activity.is_some());
    let manual = ProjectDraft {
        name: "名前を変更".into(),
        purpose: "目的を記録".into(),
        ..initial.details
    };
    assert!(store.save(None, manual.clone()).is_err());
    store.save(Some(&id), manual).unwrap();
    let loose = store
        .save(
            None,
            ProjectDraft {
                name: "フォルダーなし".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_ne!(id, loose);
    assert_eq!(store.import(&found.observations, Some(&root)).unwrap(), 0);
    assert_eq!(store.import(&[], Some(&root)).unwrap(), 0);

    drop(store);
    fs::rename(&project, workspace.join("renamed")).unwrap();
    let store = Store::open(&db).unwrap();
    let saved = store.dashboard().unwrap();
    assert_eq!(saved.projects.len(), 2);
    let imported = saved.projects.iter().find(|entry| entry.id == id).unwrap();
    assert_eq!(imported.details.name, "名前を変更");
    assert_eq!(imported.details.purpose, "目的を記録");
    assert_eq!(imported.sources, ["claude", "codex"]);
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
