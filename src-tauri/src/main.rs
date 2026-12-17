#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discovery;
mod evidence;
mod mcp;
mod notify;
mod setup;
mod snapshot;
mod store;
#[cfg(test)]
mod tests;
mod window_state;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::Serialize;
use store::reviews::{Change, Decision, Evidence};
use store::{Dashboard, ProjectDraft, Result, Store};
use tauri::{AppHandle, Manager, State};

struct AppState {
    store: Store,
    scan_lock: Mutex<()>,
    setup_lock: Mutex<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanReport {
    added: usize,
    detected: usize,
    unavailable_sources: usize,
}

#[tauri::command]
fn dashboard(state: State<'_, AppState>) -> Result<Dashboard> {
    state.store.dashboard()
}

#[tauri::command]
fn save_project(
    state: State<'_, AppState>,
    id: Option<String>,
    draft: ProjectDraft,
    expected_updated_at: Option<i64>,
    task_ids: Option<Vec<Option<String>>>,
) -> Result<String> {
    state
        .store
        .save_with_task_ids(id.as_deref(), draft, expected_updated_at, task_ids)
        .map(|report| report.project_id)
}

#[tauri::command]
fn ledger_version(state: State<'_, AppState>) -> Result<i64> {
    state.store.data_version()
}

#[tauri::command]
fn propose_completion(
    state: State<'_, AppState>,
    id: String,
    expected_updated_at: i64,
    task_id: String,
    evidence: Evidence,
) -> Result<store::Project> {
    state.store.change_tasks(
        &id,
        expected_updated_at,
        Change::Propose { task_id, evidence },
    )
}

#[tauri::command]
fn review_completion(
    state: State<'_, AppState>,
    id: String,
    expected_updated_at: i64,
    action: Decision,
    task_ids: Vec<String>,
) -> Result<store::Project> {
    state.store.change_tasks(
        &id,
        expected_updated_at,
        Change::Decide { action, task_ids },
    )
}

#[tauri::command]
async fn open_evidence_link(link: String) -> Result<()> {
    if !store::reviews::valid_link(&link) {
        return Err("開けない形式のリンクです。".into());
    }
    #[cfg(windows)]
    {
        use windows::{core::HSTRING, Foundation::Uri, System::Launcher};
        let error = |_| "リンクを開けませんでした。".to_owned();
        let url = Uri::CreateUri(&HSTRING::from(link)).map_err(error)?;
        if Launcher::LaunchUriAsync(&url)
            .map_err(error)?
            .await
            .map_err(error)?
        {
            return Ok(());
        }
    }
    Err("リンクを開けませんでした。URLをコピーしてご利用ください。".into())
}

#[tauri::command]
fn delete_project(state: State<'_, AppState>, id: String, expected_updated_at: i64) -> Result<()> {
    state.store.delete_project(&id, expected_updated_at)
}

#[tauri::command]
fn set_setup_commands(
    state: State<'_, AppState>,
    commands: Vec<setup::SetupCommand>,
) -> Result<()> {
    state.store.set_setup_commands(commands)
}

#[tauri::command]
async fn create_project(
    app: AppHandle,
    draft: ProjectDraft,
    selection: setup::Selection,
) -> Result<setup::Creation> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _running = state
            .setup_lock
            .try_lock()
            .map_err(|_| "別のプロジェクトを追加中です。")?;
        setup::create(&state.store, draft, selection)
    })
    .await
    .map_err(|_| "プロジェクトの追加処理を完了できませんでした。")?
}

#[tauri::command]
async fn retry_project_setup(
    app: AppHandle,
    project_id: String,
    folder: String,
    selection: setup::Selection,
) -> Result<Vec<setup::StepResult>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _running = state
            .setup_lock
            .try_lock()
            .map_err(|_| "別のプロジェクトを追加中です。")?;
        setup::retry(&state.store, &project_id, &folder, selection)
    })
    .await
    .map_err(|_| "連動処理を完了できませんでした。")?
}

#[tauri::command]
fn set_scan_root(state: State<'_, AppState>, path: String) -> Result<()> {
    state.store.set_scan_root(&path)
}

#[tauri::command]
async fn scan_projects(app: AppHandle) -> Result<ScanReport> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _running = state
            .scan_lock
            .try_lock()
            .map_err(|_| "すでにスキャン中です。")?;
        let root = state.store.scan_root()?;
        let registered = state.store.registered_paths()?;
        let found = discovery::scan(
            discovery::local_sources(),
            root.as_deref().map(Path::new),
            &registered,
        );
        let detected = found
            .observations
            .iter()
            .map(|entry| &entry.key)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let added = state.store.import(&found.observations, root.as_deref())?;
        Ok(ScanReport {
            added,
            detected,
            unavailable_sources: found.unavailable_sources,
        })
    })
    .await
    .map_err(|_| "スキャンを完了できませんでした。")?
}

#[tauri::command]
fn export_projects(state: State<'_, AppState>) -> Result<String> {
    state.store.export_projects()
}

fn data_directory(app: &AppHandle) -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("ATLAS_CUE_DATA_DIR") {
        let path = PathBuf::from(dir);
        if !path.is_absolute() {
            return Err("ATLAS_CUE_DATA_DIR に絶対パスを指定してください。".into());
        }
        return Ok(path);
    }
    app.path()
        .app_local_data_dir()
        .map_err(|_| "データの保存先を解決できませんでした。".into())
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if let Some("--mcp" | "--mcp-enrich") = mode.as_deref().and_then(std::ffi::OsStr::to_str) {
        let can_enrich = mode.as_deref() == Some(std::ffi::OsStr::new("--mcp-enrich"));
        let path = args
            .next()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        match (path, args.next()) {
            (Some(path), None) => {
                if let Err(error) = run_mcp(path, can_enrich) {
                    eprintln!("atlas-cue MCP: {error}");
                    std::process::exit(1);
                }
                return;
            }
            _ => {
                eprintln!("Usage: atlas-cue --mcp <absolute projects.json> | --mcp-enrich <absolute atlas-cue.sqlite3>");
                std::process::exit(2);
            }
        }
    }
    tauri::Builder::default()
        .setup(|app| {
            let dir = data_directory(app.handle()).map_err(std::io::Error::other)?;
            std::fs::create_dir_all(&dir)?;
            let store =
                Store::open(&dir.join("atlas-cue.sqlite3")).map_err(std::io::Error::other)?;
            app.manage(AppState {
                store,
                scan_lock: Mutex::new(()),
                setup_lock: Mutex::new(()),
            });
            if let Some(window) = app.get_webview_window("main") {
                window_state::restore(&window, &dir);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            dashboard,
            ledger_version,
            propose_completion,
            review_completion,
            open_evidence_link,
            save_project,
            delete_project,
            set_setup_commands,
            create_project,
            retry_project_setup,
            scan_projects,
            set_scan_root,
            export_projects
        ])
        .run(tauri::generate_context!())
        .expect("failed to start atlas-cue");
}

fn run_mcp(path: PathBuf, can_enrich: bool) -> Result<()> {
    let store = if can_enrich {
        Some(Store::open_existing(&path)?)
    } else {
        None
    };
    mcp::serve(
        &path,
        store.as_ref(),
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
    .map_err(|error| error.to_string())
}
