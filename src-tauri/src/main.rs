#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discovery;
mod setup;
mod store;
#[cfg(test)]
mod tests;

use std::{io::Write, path::Path, sync::Mutex};

use chrono::Utc;
use serde::Serialize;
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
) -> Result<String> {
    state.store.save(id.as_deref(), draft)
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
        let found = discovery::scan(discovery::local_sources(), root.as_deref().map(Path::new));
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
fn export_projects(app: AppHandle, state: State<'_, AppState>) -> Result<String> {
    let destination = data_directory(&app)?;
    let path = destination.join("projects.json");
    let snapshot = state.store.dashboard()?;
    let document = serde_json::json!({
        "schemaVersion": 1,
        "exportedAt": Utc::now().to_rfc3339(),
        "projects": snapshot.projects,
    });
    let failure = |error| {
        eprintln!("atlas-cue export: {error}");
        "JSON を書き出せませんでした。".to_owned()
    };
    let mut file = tempfile::NamedTempFile::new_in(&destination).map_err(failure)?;
    serde_json::to_writer_pretty(&mut file, &document).map_err(|error| failure(error.into()))?;
    file.write_all(b"\n").map_err(failure)?;
    file.as_file().sync_all().map_err(failure)?;
    file.persist(&path).map_err(|error| failure(error.error))?;
    Ok(path.to_string_lossy().into_owned())
}

fn data_directory(app: &AppHandle) -> Result<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("ATLAS_CUE_DATA_DIR") {
        let path = std::path::PathBuf::from(dir);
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
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            dashboard,
            save_project,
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
