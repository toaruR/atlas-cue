//! メインウィンドウの位置・サイズ・最大化状態を終了時に保存し、次回起動時に戻す。

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use tauri::{PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, WindowEvent};

const FILE_NAME: &str = "window-state.json";
/// 復元先として認める、画面内に見えていなければならない最小の幅・高さ(物理ピクセル)。
const VISIBLE_MARGIN: i32 = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

fn read(path: &Path) -> Option<Bounds> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// 保存された矩形の一部がいずれかのモニターに十分見えていれば true。
pub fn is_visible(bounds: &Bounds, monitors: &[(i32, i32, u32, u32)]) -> bool {
    if bounds.width < 200 || bounds.height < 150 {
        return false;
    }
    let right = bounds.x.saturating_add(bounds.width as i32);
    let bottom = bounds.y.saturating_add(bounds.height as i32);
    monitors.iter().any(|&(x, y, width, height)| {
        let overlap_x = right.min(x + width as i32) - bounds.x.max(x);
        // タイトルバー付近が見えているかを確認する。
        let title_visible = bounds.y >= y && bounds.y < y + height as i32 - VISIBLE_MARGIN / 2;
        overlap_x >= VISIBLE_MARGIN && title_visible && bottom > y
    })
}

pub fn restore<R: Runtime>(window: &WebviewWindow<R>, dir: &Path) {
    let path = dir.join(FILE_NAME);
    if let Some(bounds) = read(&path) {
        let monitors: Vec<_> = window
            .available_monitors()
            .unwrap_or_default()
            .iter()
            .map(|monitor| {
                let area = monitor.work_area();
                (
                    area.position.x,
                    area.position.y,
                    area.size.width,
                    area.size.height,
                )
            })
            .collect();
        if is_visible(&bounds, &monitors) {
            let _ = window.set_size(PhysicalSize::new(bounds.width, bounds.height));
            let _ = window.set_position(PhysicalPosition::new(bounds.x, bounds.y));
        }
        if bounds.maximized {
            let _ = window.maximize();
        }
    }
    let _ = window.show();
    track(window, path);
}

/// 最大化・最小化中でない間の矩形を覚えておき、閉じるときに書き出す。
fn track<R: Runtime>(window: &WebviewWindow<R>, path: PathBuf) {
    let handle = window.clone();
    let normal = Mutex::new(read(&path));
    window.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let busy =
                handle.is_maximized().unwrap_or(true) || handle.is_minimized().unwrap_or(true);
            if busy {
                return;
            }
            if let (Ok(position), Ok(size)) = (handle.outer_position(), handle.inner_size()) {
                *normal.lock().unwrap_or_else(|e| e.into_inner()) = Some(Bounds {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                    maximized: false,
                });
            }
        }
        WindowEvent::CloseRequested { .. } => {
            let Some(mut bounds) = *normal.lock().unwrap_or_else(|e| e.into_inner()) else {
                return;
            };
            bounds.maximized = handle.is_maximized().unwrap_or(false);
            if let Ok(json) = serde_json::to_vec(&bounds) {
                let _ = std::fs::write(&path, json);
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::{is_visible, Bounds};

    const SCREEN: [(i32, i32, u32, u32); 1] = [(0, 0, 1920, 1040)];

    fn bounds(x: i32, y: i32) -> Bounds {
        Bounds {
            x,
            y,
            width: 1280,
            height: 820,
            maximized: false,
        }
    }

    #[test]
    fn accepts_window_on_screen() {
        assert!(is_visible(&bounds(100, 50), &SCREEN));
    }

    #[test]
    fn rejects_window_on_removed_monitor() {
        assert!(!is_visible(&bounds(2500, 50), &SCREEN));
        assert!(!is_visible(&bounds(100, -400), &SCREEN));
    }

    #[test]
    fn rejects_tiny_window() {
        let mut tiny = bounds(0, 0);
        tiny.width = 10;
        assert!(!is_visible(&tiny, &SCREEN));
    }
}
