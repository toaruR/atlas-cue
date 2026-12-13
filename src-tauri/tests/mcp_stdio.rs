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
fn mcp_process_reads_the_current_snapshot_and_only_lists_a_read_tool() {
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
    let response = request(2, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "get_project_context");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);

    let tool = json!({"name": "get_project_context"});
    assert_eq!(
        request(3, "tools/call", tool.clone())["result"]["isError"],
        true
    );
    let publish = |progress| {
        let document = json!({"schemaVersion": 1, "exportedAt": "2026-01-02T03:00:00Z", "projects": [
            {"id": "active", "name": "進行中", "progress": progress, "nextStep": "確認する",
             "sources": ["codex"], "updatedAt": 1, "lastActivity": 2},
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
    assert_eq!(
        all["projects"][0]["updatedAt"],
        "1970-01-01T09:00:00.001+09:00"
    );
    assert_eq!(
        all["projects"][0]["lastActivity"],
        "1970-01-01T09:00:00.002+09:00"
    );
    assert_eq!(all["projects"][1]["lastActivity"], Value::Null);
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

    process.finish();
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
