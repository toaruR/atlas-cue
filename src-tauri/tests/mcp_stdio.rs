use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use serde_json::{json, Value};

struct McpProcess {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl McpProcess {
    fn start(mode: &str, path: &Path) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_atlas-cue"))
            .arg(mode)
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        Self {
            process,
            input,
            output,
        }
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        writeln!(
            self.input,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params,
            })
        )
        .unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id);
        response
    }

    fn call(&mut self, id: u64, name: &str, arguments: Value) -> Value {
        self.request(
            id,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
    }

    fn finish(mut self) {
        drop(self.input);
        assert!(self.process.wait().unwrap().success());
    }
}

fn content(response: Value) -> Value {
    assert_ne!(response["result"]["isError"], true, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn mcp_can_propose_but_cannot_confirm_or_corrupt_legacy_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("atlas-cue.sqlite3");
    let project = dir.path().join("project");
    fs::create_dir_all(project.join(".git/objects")).unwrap();
    fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut writer = McpProcess::start("--mcp-enrich", &db);
    let mut reader = McpProcess::start("--mcp", &dir.path().join("projects.json"));
    let tools = writer.request(0, "tools/list", json!({}));
    assert!(tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "propose_task_completion"));
    // Seed the original format without any task IDs.
    conn.execute("INSERT INTO projects(id,name,path,remaining_tasks,updated_at) VALUES('p','project',?1,?2,1)",
        [project.to_str().unwrap(),r#"[{"title":"first","priority":1},{"title":"second","priority":2}]"#]).unwrap();
    let args = json!({"projectId":"p"});
    let context = content(writer.call(1, "get_project_context", args.clone()));
    let p = &context["projects"][0];
    let id = &p["taskReview"]["active"][0]["id"];
    let tool = "propose_task_completion";
    let links = json!(["codex://threads/12345678-abcd-1234-1234-123456789012"]);
    let proposal = json!({"projectId":"p","expectedUpdatedAt":p["updatedAt"],"taskId":id,
        "note":"Windows確認済み。WSLは対象外。","links":links});
    assert_eq!(
        reader.call(2, tool, proposal.clone())["error"]["code"],
        -32602
    );
    let result = content(writer.call(3, tool, proposal.clone()));
    assert_eq!(result["pendingApproval"], true);
    assert_eq!(result["snapshotUpdated"], true);
    assert_eq!(writer.call(4, tool, proposal)["result"]["isError"], true);
    assert_eq!(
        writer.call(5, "review_completion", json!({"action":"approve"}))["error"]["code"],
        -32602
    );
    for client in [&mut writer, &mut reader] {
        let context = content(client.call(6, "get_project_context", args.clone()));
        let project = &context["projects"][0];
        assert_eq!(project["remainingTasks"], p["remainingTasks"]);
        assert_eq!(
            project["taskReview"]["active"][0]["candidate"]["links"],
            links
        );
        assert_eq!(project["taskReview"]["history"], json!([]));
        let summary = content(client.call(7, "get_project_briefing", args.clone()));
        assert_eq!(summary["projects"][0]["completionCandidateCount"], 1);
        assert_eq!(summary["projects"][0]["remainingTaskCount"], 2);
    }
    let saved=content(writer.call(8,"update_project",json!({"projectId":"p","expectedUpdatedAt":result["updatedAt"],
        "updates":{"remainingTasks":[{"title":"first","priority":3},{"title":"second","priority":1}]}})));
    let context = content(writer.call(9, "get_project_context", args.clone()));
    assert_eq!(context["projects"][0]["taskReview"]["active"][1]["id"], *id);
    assert_eq!(
        context["projects"][0]["taskReview"]["active"][1]["candidate"]["links"],
        links
    );
    assert!(writer.call(
        10,
        "update_project",
        json!({"projectId":"p","expectedUpdatedAt":saved["updatedAt"],
        "updates":{"taskReview":{"history":[]}}})
    )["error"]
        .is_object());
    reader.finish();
    writer.finish();
}

#[test]
fn mcp_process_reads_the_current_snapshot_and_only_lists_read_tools() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("状況 export.json");
    let mut process = McpProcess::start("--mcp", &path);
    let mut request = |id, method, params| process.request(id, method, params);
    let response = request(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "atlas-cue-test", "version": "1"}
        }),
    );
    assert_eq!(response["result"]["protocolVersion"], "2025-11-25");
    assert!(response["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("--mcp-enrich"));
    assert_eq!(
        response["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("notify_desktop"),
        cfg!(windows)
    );
    let response = request(2, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), if cfg!(windows) { 3 } else { 2 });
    assert_eq!(tools[0]["name"], "get_project_context");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[1]["name"], "get_project_briefing");
    assert_eq!(tools[1]["annotations"]["readOnlyHint"], true);
    if cfg!(windows) {
        // Notifications change no data, so the read-only mode offers them too.
        assert_eq!(tools[2]["name"], "notify_desktop");
        assert_eq!(tools[2]["annotations"]["destructiveHint"], false);
        for (id, arguments) in [
            (90, json!({"title": "完了"})),
            (91, json!({"title": " ", "message": "ビルド完了"})),
            (92, json!({"title": "完了", "message": "x".repeat(1001)})),
            (93, json!({"title": "完了", "message": "ok", "sound": true})),
        ] {
            let response = request(
                id,
                "tools/call",
                json!({"name": "notify_desktop", "arguments": arguments}),
            );
            assert_eq!(response["error"]["code"], -32602, "{response}");
        }
    }

    let tool = json!({"name": "get_project_context"});
    assert_eq!(
        request(3, "tools/call", tool.clone())["result"]["isError"],
        true
    );
    let publish = |progress| {
        let document = json!({"schemaVersion": 1, "exportedAt": "2026-01-02T03:00:00Z", "projects": [
            {"id": "active", "name": "進行中", "progress": progress, "nextStep": "確認する",
             "sources": ["codex"], "priority": 3, "updatedAt": 1, "lastActivity": 2},
            {"id": "other", "name": "別案件", "sources": [], "updatedAt": 3, "lastActivity": null}
        ]});
        fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    };
    publish("確認待ち");
    let all = content(request(4, "tools/call", tool));
    assert_eq!(all["schemaVersion"], 2);
    assert_eq!(all["exportedAt"], "2026-01-02T12:00:00.000+09:00");
    assert_eq!(all["projects"].as_array().unwrap().len(), 2);
    assert_eq!(all["projects"][0]["progress"], "確認待ち");
    assert_eq!(all["projects"][0]["remainingTasks"], json!([]));
    assert_eq!(
        all["projects"][0]["updatedAt"],
        "1970-01-01T09:00:00.001+09:00"
    );
    assert_eq!(
        all["projects"][0]["lastActivity"],
        "1970-01-01T09:00:00.002+09:00"
    );
    assert_eq!(all["projects"][1]["lastActivity"], Value::Null);
    assert_eq!(all["projects"][1]["priority"], Value::Null);
    let definitions = &all["statusDefinitions"];
    let values = definitions["values"].as_array().unwrap();
    assert_eq!(
        values
            .iter()
            .map(|entry| entry["value"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "not_started",
            "in_progress",
            "waiting",
            "on_hold",
            "completed"
        ]
    );
    assert_eq!(values[2]["label"], "対応待ち");
    assert_eq!(values[3]["label"], "保留");
    assert!(values
        .iter()
        .all(|entry| !entry["description"].as_str().unwrap().is_empty()));
    assert_eq!(definitions["unset"]["value"], Value::Null);
    assert_eq!(definitions["unset"]["label"], "未設定");
    publish("完了");
    let one = content(request(
        5,
        "tools/call",
        json!({
            "name": "get_project_context", "arguments": {"projectId": "active"}
        }),
    ));
    assert_eq!(one["projects"].as_array().unwrap().len(), 1);
    assert_eq!(one["projects"][0]["progress"], "完了");
    assert_eq!(&one["statusDefinitions"], definitions);
    let unknown = request(
        6,
        "tools/call",
        json!({
            "name": "get_project_context", "arguments": {"projectId": "unknown"}
        }),
    );
    assert_eq!(unknown["result"]["isError"], true);
    let mutation = request(7, "tools/call", json!({"name": "update_project"}));
    assert_eq!(mutation["error"]["code"], -32602);
    for name in ["get_project_handoffs", "append_project_handoff"] {
        assert_eq!(
            request(8, "tools/call", json!({"name":name}))["error"]["code"],
            -32602
        );
    }
    let overview = content(process.call(9, "get_project_briefing", json!({"limit":1})));
    assert_eq!(overview["source"], "snapshot");
    assert_eq!(overview["handoffsAvailable"], false);
    assert_eq!(overview["total"], 2);
    assert_eq!(overview["nextOffset"], 1);
    assert_eq!(overview["projects"][0]["id"], "other");
    let ranked = content(process.call(
        15,
        "get_project_briefing",
        json!({"sort":"priority","limit":1}),
    ));
    assert_eq!(ranked["projects"][0]["id"], "active");
    assert_eq!(ranked["projects"][0]["priority"], 3);
    assert_eq!(ranked["nextOffset"], 1);
    assert!(overview["projects"][0]["activityAfterUpdate"].is_null());
    let page = content(process.call(
        10,
        "get_project_briefing",
        json!({
            "statuses":[null], "offset":1, "since":"1970-01-01T00:00:00.002Z"
        }),
    ));
    assert!(page["nextOffset"].is_null());
    assert_eq!(page["projects"][0]["id"], "active");
    assert_eq!(page["projects"][0]["activityAfterUpdate"], true);
    assert_eq!(
        page["projects"][0]["missingFields"],
        json!(["purpose", "goal"])
    );
    assert_eq!(
        page["projects"][0]["changedAt"],
        page["projects"][0]["lastActivity"]
    );
    let empty = content(process.call(11, "get_project_briefing", json!({"statuses":["waiting"]})));
    assert_eq!(empty["total"], 0);
    for args in [
        json!({"limit":0}),
        json!({"limit":51}),
        json!({"since":"yesterday"}),
        json!({"statuses":[]}),
        json!({"projectId":"missing"}),
    ] {
        assert_eq!(
            process.call(12, "get_project_briefing", args)["result"]["isError"],
            true
        );
    }

    process.finish();
}

#[test]
fn agents_exchange_handoffs_without_overwriting_the_ledger_or_exporting_reports() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("atlas-cue.sqlite3");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut writer = McpProcess::start("--mcp-enrich", &db);
    let response = writer.request(1, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap();
    for (name, read) in [
        ("get_project_briefing", true),
        ("get_project_handoffs", true),
        ("append_project_handoff", false),
    ] {
        assert!(tools
            .iter()
            .any(|t| t["name"] == name && t["annotations"]["readOnlyHint"] == read));
    }
    for id in ["a", "b", "new"] {
        let folder = directory.path().join(id);
        fs::create_dir_all(folder.join(".git/objects")).unwrap();
        fs::write(folder.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        if id != "new" {
            conn.execute("INSERT INTO projects (id, name, path, progress, status, updated_at) VALUES (?1, ?1, ?2, '人が入力', 2, 1)",
                [id, folder.to_str().unwrap()]).unwrap();
        }
    }
    conn.execute("UPDATE scan_settings SET last_scan=2", [])
        .unwrap();
    let mut reader = McpProcess::start("--mcp-enrich", &db);
    let a = json!({"projectId":"a"});
    let overview = content(reader.call(2, "get_project_briefing", json!({"statuses":["waiting"]})));
    assert_eq!(overview["lastScanAt"], "1970-01-01T09:00:00.002+09:00");
    assert_eq!(overview["total"], 2);
    assert_eq!(overview["projects"][0]["id"], "a");
    let revision = &overview["projects"][0]["updatedAt"];
    let report = json!({
        "projectId":"a","expectedUpdatedAt":revision,
        "entry":{"author":"Codex","summary":"試験成功","verification":"API_KEY=abcdef","blocker":"レビュー待ち",
                 "nextStep":"手順を公開","question":"公開してよい？"}
    });
    let saved = content(writer.call(3, "append_project_handoff", report.clone()));
    assert_eq!(saved["updatedAt"], *revision);
    let first = &saved["handoff"];
    assert!(first["createdAt"].as_str().unwrap().ends_with("+09:00"));
    assert!(!first["verification"].as_str().unwrap().contains("abcdef"));
    let fresh = content(reader.call(
        4,
        "get_project_briefing",
        json!({"since":first["createdAt"]}),
    ));
    assert_eq!(fresh["total"], 1);
    assert_eq!(
        fresh["projects"][0]["latestHandoff"]["question"],
        "公開してよい？"
    );
    assert_eq!(fresh["projects"][0]["progress"], "人が入力");
    assert_eq!(fresh["projects"][0]["updatedAt"], *revision);
    let reply = json!({"projectId":"a","expectedUpdatedAt":revision,
        "entry":{"author":"Claude Code","summary":"承認を確認中","replyTo":first["id"]}});
    let mut other = reply.clone();
    other["projectId"] = json!("b");
    let mut stale = report.clone();
    stale["expectedUpdatedAt"] = json!("1970-01-01T00:00:00Z");
    let mut blank = report.clone();
    blank["entry"]["summary"] = json!("  ");
    let mut long = report.clone();
    long["entry"]["question"] = json!("あ".repeat(601));
    for invalid in [other, stale, blank, long] {
        assert_eq!(
            reader.call(5, "append_project_handoff", invalid)["result"]["isError"],
            true
        );
    }
    let answered = content(reader.call(6, "append_project_handoff", reply));
    assert_eq!(answered["handoff"]["replyTo"], first["id"]);
    reader.finish();
    writer.finish();

    let mut reader = McpProcess::start("--mcp-enrich", &db);
    let history = content(reader.call(
        7,
        "get_project_handoffs",
        json!({"projectId":"a","limit":1}),
    ));
    assert_eq!(history["handoffs"], json!([answered["handoff"]]));
    assert_eq!(history["nextBeforeId"], answered["handoff"]["id"]);
    let older = content(reader.call(
        8,
        "get_project_handoffs",
        json!({"projectId":"a","beforeId":history["nextBeforeId"]}),
    ));
    assert_eq!(older["handoffs"], json!([first]));
    assert!(older["nextBeforeId"].is_null());
    let exported = fs::read_to_string(directory.path().join("projects.json")).unwrap();
    assert!(!exported.contains("試験成功"));
    assert!(!exported.contains("承認を確認中"));
    assert!(exported.contains("人が入力"));
    let empty = content(reader.call(9, "get_project_handoffs", json!({"projectId":"b"})));
    assert_eq!(empty["handoffs"], json!([]));
    let moved = content(reader.call(
        10,
        "update_project",
        json!({"projectId":"a","expectedUpdatedAt":revision,
        "updates":{"path":directory.path().join("new")}}),
    ));
    let empty = content(reader.call(11, "get_project_handoffs", a));
    assert_eq!(empty["updatedAt"], moved["updatedAt"]);
    assert_eq!(empty["handoffs"], json!([]));
    reader.finish();
}

#[test]
fn remaining_tasks_are_validated_and_shared_by_both_mcp_modes() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("atlas-cue.sqlite3");
    let project = directory.path().join("project");
    fs::create_dir_all(project.join(".git/objects")).unwrap();
    fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut writer = McpProcess::start("--mcp-enrich", &db);
    let tools = writer.request(1, "tools/list", json!({}));
    let update = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "update_project")
        .unwrap();
    assert_eq!(
        update["inputSchema"]["properties"]["updates"]["properties"]["remainingTasks"]["type"],
        "array"
    );
    conn.execute(
        "INSERT INTO projects (id, name, path, next_step, updated_at) VALUES ('p', 'test', ?1, '次の一手', 1)",
        [project.to_str().unwrap()],
    ).unwrap();
    let args = json!({"projectId":"p"});
    let context = content(writer.call(2, "get_project_context", args.clone()));
    let revision = &context["projects"][0]["updatedAt"];
    for priority in [json!(0), json!(1.2), json!(65536), json!("1")] {
        let invalid = writer.call(
            3,
            "update_project",
            json!({
                "projectId":"p","expectedUpdatedAt":revision,"updates":{"priority":priority}
            }),
        );
        assert_eq!(invalid["result"]["isError"], true);
    }
    for task in [
        json!({"title":"　 "}),
        json!({"title":"a","importance":"urgent"}),
        json!({"title":"a","priority":0}),
        json!({"title":"a","priority":1.5}),
        json!({"title":"a","priority":65536}),
        json!({"title":"a","rank":1}),
    ] {
        let response = writer.call(
            3,
            "update_project",
            json!({
                "projectId":"p", "expectedUpdatedAt":revision,
                "updates":{"nextStep":"変更不可","remainingTasks":[task]}
            }),
        );
        assert_eq!(response["result"]["isError"], true);
    }
    let saved = content(writer.call(
        4,
        "update_project",
        json!({
            "projectId":"p","expectedUpdatedAt":revision,
            "updates":{"priority":5,"remainingTasks":[
                {"title":"未設定"}, {"title":"後で","priority":2,"importance":"high"},
                {"title":" 先に ","priority":1,"importance":"low"}
            ]}
        }),
    ));
    let edited = content(writer.call(
        5,
        "update_project",
        json!({
            "projectId":"p","expectedUpdatedAt":saved["updatedAt"],"updates":{"progress":"進行中"}
        }),
    ));
    let mut reader = McpProcess::start("--mcp", &directory.path().join("projects.json"));
    for client in [&mut writer, &mut reader] {
        let context = content(client.call(6, "get_project_context", args.clone()));
        let project = &context["projects"][0];
        assert_eq!(project["nextStep"], "次の一手");
        assert_eq!(project["priority"], 5);
        assert_eq!(
            project["remainingTasks"],
            json!([
                {"title":"先に","priority":1,"importance":"low"},
                {"title":"後で","priority":2,"importance":"high"},
                {"title":"未設定","priority":null,"importance":null}
            ])
        );
        let briefing = content(client.call(7, "get_project_briefing", args.clone()));
        assert_eq!(briefing["projects"][0]["remainingTaskCount"], 3);
        assert_eq!(briefing["projects"][0]["priority"], 5);
        assert_eq!(
            briefing["projects"][0]["topRemainingTask"],
            project["remainingTasks"][0]
        );
    }
    let cleared = content(writer.call(
        10, "update_project",
        json!({"projectId":"p","expectedUpdatedAt":edited["updatedAt"],"updates":{"priority":null}}),
    ));
    let overview = content(reader.call(11, "get_project_briefing", args.clone()));
    assert_eq!(overview["projects"][0]["priority"], Value::Null);
    assert_eq!(overview["projects"][0]["topRemainingTask"]["priority"], 1);
    content(writer.call(
        8,
        "update_project",
        json!({
            "projectId":"p","expectedUpdatedAt":cleared["updatedAt"],"updates":{"remainingTasks":[]}
        }),
    ));
    let briefing = content(reader.call(9, "get_project_briefing", args));
    assert_eq!(briefing["projects"][0]["remainingTaskCount"], 0);
    assert_eq!(briefing["projects"][0]["topRemainingTask"], Value::Null);
    reader.finish();
    writer.finish();
}

#[test]
fn database_mcp_updates_only_requested_fields_and_checks_the_revision() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("atlas-cue.sqlite3");
    let project = directory.path().join("対象 プロジェクト");
    fs::create_dir_all(project.join(".git/objects")).unwrap();
    fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut process = McpProcess::start("--mcp-enrich", &db);
    let tools = process.request(1, "tools/list", json!({}));
    assert!(tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| {
            tool["name"] == "update_project" && tool["annotations"]["readOnlyHint"] == false
        }));
    conn.execute(
        "INSERT INTO projects (id, name, path, goal, progress, updated_at)
         VALUES ('project', '元の名前', ?1, '元の目標', '対応中', 1)",
        [project.to_str().unwrap()],
    )
    .unwrap();
    let path = directory.path().join("projects.json");
    let project_args = json!({"projectId": "project"});
    let context = content(process.call(2, "get_project_context", project_args.clone()));
    let revision = &context["projects"][0]["updatedAt"];
    assert_eq!(revision, "1970-01-01T09:00:00.001+09:00");

    let invalid = process.call(
        3,
        "update_project",
        json!({
            "projectId": "project", "expectedUpdatedAt": revision,
            "updates": {"name": "上書きされない", "status": "unknown"}
        }),
    );
    assert_eq!(invalid["result"]["isError"], true);
    let saved = content(process.call(
        4,
        "update_project",
        json!({
            "projectId": "project", "expectedUpdatedAt": revision,
            "updates": {"status": "waiting", "nextStep": "レビュー待ち"}
        }),
    ));
    assert_eq!(saved["projectId"], "project");
    assert_eq!(saved["snapshotUpdated"], true);
    let snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let exported = &snapshot["projects"][0];
    assert_eq!(exported["name"], "元の名前");
    assert_eq!(exported["goal"], "元の目標");
    assert_eq!(exported["status"], "waiting");
    assert_eq!(exported["nextStep"], "レビュー待ち");
    assert_eq!(exported["updatedAt"], saved["updatedAt"]);

    conn.execute(
        "UPDATE projects SET goal = '同時編集', updated_at = updated_at + 1 WHERE id = 'project'",
        [],
    )
    .unwrap();
    let conflict = process.call(
        5,
        "update_project",
        json!({
            "projectId": "project", "expectedUpdatedAt": saved["updatedAt"],
            "updates": {"goal": "上書きされない", "status": "completed"}
        }),
    );
    assert_eq!(conflict["result"]["isError"], true);
    let context = content(process.call(6, "get_project_context", project_args.clone()));
    assert_eq!(context["projects"][0]["goal"], "同時編集");
    assert_eq!(context["projects"][0]["status"], "waiting");

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let saved = content(process.call(
        7,
        "update_project",
        json!({
            "projectId": "project", "expectedUpdatedAt": context["projects"][0]["updatedAt"],
            "updates": {"status": null, "progress": ""}
        }),
    ));
    assert_eq!(saved["snapshotUpdated"], false);
    let context = content(process.call(8, "get_project_context", project_args));
    assert_eq!(context["projects"][0]["status"], Value::Null);
    assert_eq!(context["projects"][0]["progress"], "");
    assert_eq!(context["projects"][0]["goal"], "同時編集");
    process.finish();
}

#[test]
fn task_view_runs_the_sync_flow_without_returning_progress_or_history() {
    const MARKER: &str = "長い進捗の記録。";
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("atlas-cue.sqlite3");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut writer = McpProcess::start("--mcp-enrich", &db);
    // The first response confirms that the tables exist.
    let schema = writer.request(1, "tools/list", json!({}));
    let progress = MARKER.repeat(500);
    for id in ["p", "other"] {
        let folder = directory.path().join(id);
        fs::create_dir_all(folder.join(".git/objects")).unwrap();
        fs::write(folder.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        conn.execute(
            "INSERT INTO projects(id,name,path,progress,next_step,goal,status,remaining_tasks,updated_at)
             VALUES(?1,?1,?2,?3,?3,?3,1,?4,1)",
            [
                id,
                folder.to_str().unwrap(),
                &progress,
                r#"[{"title":"既存","importance":"high","priority":1},{"title":"未設定"}]"#,
            ],
        )
        .unwrap();
    }
    let history = json!({"active":[], "history":[{"taskId":"done","task":{"title":"済み"},
        "evidence":{"note":MARKER},"completedAt":1,"confirmedBy":"x","reopenedAt":null,
        "position":0,"revision":1}]});
    conn.execute(
        "INSERT INTO project_task_reviews(project_id,state) VALUES('p',?1)",
        [history.to_string()],
    )
    .unwrap();

    assert_eq!(
        schema["result"]["tools"][0]["inputSchema"]["properties"]["view"]["enum"],
        json!(["tasks"])
    );
    for view in [json!("full"), json!(""), json!(1), Value::Null] {
        let response = writer.call(2, "get_project_context", json!({"view":view}));
        assert_eq!(response["error"]["code"], -32602);
    }
    let missing = writer.call(
        3,
        "get_project_context",
        json!({"projectId":"missing","view":"tasks"}),
    );
    assert_eq!(missing["result"]["isError"], true);

    // Runs one sync from folder matching to proposal and returns each response's bytes.
    let mut sync = |project: &str, compact: bool| {
        let mut sizes: Vec<(&str, usize)> = Vec::new();
        let read = |id: Option<&str>| {
            let mut args = json!({});
            if let Some(id) = id {
                args["projectId"] = json!(id);
            }
            if compact {
                args["view"] = json!("tasks");
            }
            args
        };
        let mut call = |step: &'static str, tool: &str, args: Value| {
            let response = writer.call(4, tool, args);
            let text = response["result"]["content"][0]["text"].as_str().unwrap();
            sizes.push((step, text.len()));
            assert_eq!(
                text.contains(MARKER),
                !compact && tool == "get_project_context",
                "{step}"
            );
            content(response)
        };

        let all = call("list", "get_project_context", read(None));
        let folder = directory.path().join(project);
        let matched: Vec<_> = all["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["path"] == folder.to_str().unwrap())
            .collect();
        assert_eq!(matched.len(), 1);
        let id = matched[0]["id"].as_str().unwrap();
        assert_eq!(id, project);

        let before = call("read", "get_project_context", read(Some(id)));
        let before = &before["projects"][0];
        assert_eq!(before, matched[0]);
        assert_eq!(before["status"], "in_progress");
        let mut tasks = before["remainingTasks"].clone();
        assert_eq!(
            tasks,
            json!([
                {"title":"既存","importance":"high","priority":1},
                {"title":"未設定","importance":null,"priority":null}
            ])
        );
        let reused = before["taskReview"]["active"][0]["id"].clone();
        tasks.as_array_mut().unwrap().push(json!({"title":"新規"}));
        let update = json!({"projectId":id,"expectedUpdatedAt":before["updatedAt"],
            "updates":{"remainingTasks":tasks}});
        call("register", "update_project", update.clone());

        let after = call("reread", "get_project_context", read(Some(id)));
        let after = &after["projects"][0];
        let active = &after["taskReview"]["active"];
        assert_eq!(active[0]["id"], reused);
        assert_eq!(active[2]["title"], "新規");
        assert_eq!(after["remainingTasks"].as_array().unwrap().len(), 3);

        let reports = call(
            "handoffs",
            "get_project_handoffs",
            json!({"projectId":id,"limit":3}),
        );
        assert_eq!(reports["updatedAt"], after["updatedAt"]);
        call(
            "report",
            "append_project_handoff",
            json!({"projectId":id,"expectedUpdatedAt":reports["updatedAt"],
                "entry":{"author":"test","summary":"「新規」: 実装済み"}}),
        );
        let latest = call("before proposal", "get_project_context", read(Some(id)));
        let proposal = json!({"projectId":id,"taskId":active[2]["id"],
            "expectedUpdatedAt":latest["projects"][0]["updatedAt"],"note":"テスト成功"});
        call("propose", "propose_task_completion", proposal);
        let last = call("confirm", "get_project_context", read(Some(id)));
        if compact {
            let pending: Vec<_> = last["projects"][0]["taskReview"]["active"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["pendingApproval"].as_bool().unwrap())
                .collect();
            assert_eq!(pending, [false, false, true]);
        }

        // The revision read before registration is now stale.
        let conflict = writer.call(5, "update_project", update);
        assert_eq!(conflict["result"]["isError"], true);
        let total: usize = sizes.iter().map(|(_, size)| size).sum();
        println!("compact={compact} total={total} {sizes:?}");
        total
    };
    let compact = sync("p", true);
    let full = sync("other", false);
    assert!(compact * 5 < full, "{compact} / {full}");

    let args = json!({"projectId":"p"});
    let detail = content(writer.call(6, "get_project_context", args.clone()));
    let entry = &detail["projects"][0];
    assert_eq!(detail["schemaVersion"], 2);
    assert!(detail["statusDefinitions"].is_object());
    assert_eq!(entry["progress"], progress);
    assert_eq!(entry["taskReview"]["history"][0]["taskId"], "done");
    assert_eq!(
        entry["taskReview"]["active"][2]["candidate"]["note"],
        "テスト成功"
    );
    let mut args = args;
    args["view"] = json!("tasks");
    let light = content(writer.call(7, "get_project_context", args.clone()));
    let bytes = |value: &Value| value.to_string().len();
    println!(
        "same project: full={} compact={}",
        bytes(&detail),
        bytes(&light)
    );
    let mut keys: Vec<_> = light["projects"][0].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "id",
            "name",
            "path",
            "remainingTasks",
            "status",
            "taskReview",
            "updatedAt"
        ]
    );
    assert!(light["projects"][0]["taskReview"]["history"].is_null());

    let mut reader = McpProcess::start("--mcp", &directory.path().join("projects.json"));
    let exported = content(reader.call(8, "get_project_context", args));
    assert_eq!(exported["projects"], light["projects"]);
    reader.finish();
    writer.finish();
}
