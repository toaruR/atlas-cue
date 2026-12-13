use std::{
    io::{self, Read},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
};

use serde::{Deserialize, Serialize};

use crate::{
    discovery,
    store::{ProjectDraft, Result, Store},
};

pub const PROJECT_DIRECTORY: &str = "{projectDir}";
const GIT_LABEL: &str = "Git リポジトリを初期化";
pub const KIT_DIRECTORY: &str = r"D:\vagrant\harnesses\simple";
const OUTPUT_LIMIT: usize = 4096;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupCommand {
    pub id: String,
    pub label: String,
    pub program: String,
    pub working_directory: String,
    pub args: Vec<String>,
}

impl SetupCommand {
    pub fn example() -> Self {
        Self {
            id: "4c1ab005-9970-4c42-acd7-043336358d0b".into(),
            label: "Knowledge Kit ＋ verification-promote".into(),
            program: "python".into(),
            working_directory: KIT_DIRECTORY.into(),
            args: vec![
                "install_kit.py".into(),
                "--enable-verification-promote".into(),
                PROJECT_DIRECTORY.into(),
            ],
        }
    }

    pub fn validate(&mut self) -> Result<()> {
        self.label = self.label.trim().to_owned();
        self.program = self.program.trim().to_owned();
        self.working_directory = self.working_directory.trim().to_owned();
        if self.label.is_empty() || self.program.is_empty() {
            return Err("連動コマンドの名前と実行ファイルを入力してください。".into());
        }
        let program = Path::new(&self.program);
        if program.file_name().is_none()
            || (!program.is_absolute() && self.program.contains(['/', '\\']))
            || self.program.contains(['"', '\0', '\n', '\r'])
            || (cfg!(windows)
                && program.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                }))
        {
            return Err(
                "実行ファイルには python などの名前か、実行ファイルの絶対パスを指定してください。"
                    .into(),
            );
        }
        let example = if cfg!(windows) {
            r"D:\project"
        } else {
            "/project"
        };
        let directory = self.working_directory.replace(PROJECT_DIRECTORY, example);
        if !directory.is_empty() && !Path::new(&directory).is_absolute() {
            return Err("作業フォルダーには絶対パスか {projectDir} を指定してください。".into());
        }
        if self.args.iter().any(|arg| arg.contains(['\0', '\n', '\r'])) {
            return Err("引数は1行に1つずつ入力してください。".into());
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub initialize_git: bool,
    pub command_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Succeeded,
    AlreadyPresent,
    Failed,
    Pending,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepResult {
    pub command_id: Option<String>,
    pub label: String,
    pub status: Status,
    pub detail: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Creation {
    pub project_id: String,
    pub steps: Vec<StepResult>,
}

pub fn create(store: &Store, draft: ProjectDraft, selection: Selection) -> Result<Creation> {
    if draft.name.trim().is_empty() {
        return Err("プロジェクト名を入力してください。".into());
    }
    let mut plan = prepare(store, &draft.path, selection)?;
    let mut steps = Vec::new();
    if let Some(step) = plan.run_git() {
        if let Some(error) = step.detail.as_ref() {
            return Err(format!("Git リポジトリを初期化できませんでした。\n{error}"));
        }
        steps.push(step);
    }
    plan.initialize_git = false;
    let project_id = store.save(None, draft)?;
    steps.extend(plan.run());
    Ok(Creation { project_id, steps })
}

pub fn retry(
    store: &Store,
    id: &str,
    folder: &str,
    selection: Selection,
) -> Result<Vec<StepResult>> {
    let plan = prepare(store, folder, selection)?;
    if let Some(path) = &plan.folder {
        store.verify_project_folder(id, path)?;
    }
    Ok(plan.run())
}

struct Plan {
    folder: Option<String>,
    initialize_git: bool,
    commands: Vec<SetupCommand>,
}

fn prepare(store: &Store, folder: &str, selection: Selection) -> Result<Plan> {
    if !selection.initialize_git && selection.command_ids.is_empty() {
        return Ok(Plan {
            folder: None,
            initialize_git: false,
            commands: Vec::new(),
        });
    }
    let path = Path::new(folder.trim());
    if !path.is_absolute() || !path.is_dir() {
        return Err("連動処理には実在する追加フォルダーを指定してください。".into());
    }
    let folder =
        discovery::canonical_directory(path).ok_or("追加フォルダーを解決できませんでした。")?;
    let commands: Vec<_> = store
        .setup_commands()?
        .into_iter()
        .filter(|command| selection.command_ids.contains(&command.id))
        .collect();
    if commands.len() != selection.command_ids.len() {
        return Err("連動コマンドの設定が変わりました。新規追加画面を開き直してください。".into());
    }
    Ok(Plan {
        folder: Some(folder),
        initialize_git: selection.initialize_git,
        commands,
    })
}

impl Plan {
    fn run_git(&self) -> Option<StepResult> {
        let folder = self.folder.as_deref().filter(|_| self.initialize_git)?;
        Some(run_step(None, GIT_LABEL.to_owned(), || {
            if discovery::FolderResolver::default()
                .candidate(folder)
                .is_some()
            {
                return Ok(Status::AlreadyPresent);
            }
            initialize_git(Path::new(folder))
        }))
    }

    fn run(self) -> Vec<StepResult> {
        let mut results: Vec<_> = self.run_git().into_iter().collect();
        let Some(folder) = self.folder else {
            return results;
        };
        for command in self.commands {
            let failed = results
                .last()
                .is_some_and(|step| matches!(step.status, Status::Failed | Status::Pending));
            let id = Some(command.id.clone());
            let label = command.label.clone();
            results.push(if failed {
                StepResult {
                    command_id: id,
                    label,
                    status: Status::Pending,
                    detail: None,
                }
            } else {
                run_step(id, label, || run_configured(&command, &folder))
            });
        }
        results
    }
}

fn run_step(
    command_id: Option<String>,
    label: String,
    run: impl FnOnce() -> Result<Status>,
) -> StepResult {
    let (status, detail) = match run() {
        Ok(status) => (status, None),
        Err(detail) => (Status::Failed, Some(detail)),
    };
    StepResult {
        command_id,
        label,
        status,
        detail,
    }
}

fn run_configured(command: &SetupCommand, project_dir: &str) -> Result<Status> {
    let directory = if command.working_directory.is_empty() {
        project_dir.to_owned()
    } else {
        command
            .working_directory
            .replace(PROJECT_DIRECTORY, project_dir)
    };
    if !Path::new(&directory).is_dir() {
        return Err(format!("作業フォルダーが見つかりません。\n{directory}"));
    }
    let mut process = Command::new(&command.program);
    process
        .current_dir(directory)
        .env("PYTHONIOENCODING", "utf-8")
        .args(
            command
                .args
                .iter()
                .map(|arg| arg.replace(PROJECT_DIRECTORY, project_dir)),
        );
    completed(
        capture(&mut process)
            .map_err(|error| format!("{} を起動できませんでした。\n{error}", command.program))?,
    )
}

fn initialize_git(path: &Path) -> Result<Status> {
    let mut process = git_command(path);
    let probe = capture(process.arg("rev-parse").arg("--absolute-git-dir"))
        .map_err(|error| format!("Git を起動できませんでした。\n{error}"))?;
    if probe.status.success() {
        return Ok(Status::AlreadyPresent);
    }
    if !probe.stderr.contains("not a git repository") {
        return Err(probe.failure());
    }
    for ancestor in path.ancestors() {
        match ancestor.join(".git").symlink_metadata() {
            Ok(_) => return Err(probe.failure()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("既存の Git 設定を確認できませんでした。\n{error}")),
        }
    }
    completed(
        capture(git_command(path).arg("init"))
            .map_err(|error| format!("Git を起動できませんでした。\n{error}"))?,
    )
}

pub(crate) fn git_command(path: &Path) -> Command {
    let mut process = Command::new("git");
    process.current_dir(path).env("LC_ALL", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_CEILING_DIRECTORIES",
        "GIT_INDEX_FILE",
    ] {
        process.env_remove(variable);
    }
    process
}

struct ProcessOutput {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

impl ProcessOutput {
    fn failure(&self) -> String {
        let mut message = match self.status.code() {
            Some(code) => format!("終了コード {code}"),
            None => "プロセスが中断されました。".to_owned(),
        };
        for output in [&self.stderr, &self.stdout] {
            let text = output.trim();
            if !text.is_empty() {
                message.push('\n');
                message.push_str(text);
            }
        }
        message
    }
}

fn completed(output: ProcessOutput) -> Result<Status> {
    if output.status.success() {
        Ok(Status::Succeeded)
    } else {
        Err(output.failure())
    }
}

fn capture(process: &mut Command) -> io::Result<ProcessOutput> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    collect_output(child)
}

fn collect_output(mut child: Child) -> io::Result<ProcessOutput> {
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    std::thread::scope(|scope| {
        let read_stdout = scope.spawn(move || read_tail(stdout));
        let read_stderr = scope.spawn(move || read_tail(stderr));
        let status = child.wait()?;
        Ok(ProcessOutput {
            status,
            stdout: read_stdout.join().expect("stdout reader does not panic")?,
            stderr: read_stderr.join().expect("stderr reader does not panic")?,
        })
    })
}

fn read_tail(mut stream: impl Read) -> io::Result<String> {
    let mut tail = Vec::new();
    let mut buffer = [0; OUTPUT_LIMIT];
    loop {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            return Ok(String::from_utf8_lossy(&tail).into_owned());
        }
        let overflow = (tail.len() + count).saturating_sub(OUTPUT_LIMIT);
        tail.drain(..overflow);
        tail.extend_from_slice(&buffer[..count]);
    }
}
