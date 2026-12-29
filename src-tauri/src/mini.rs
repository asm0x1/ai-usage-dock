//! Compact always-on-top desktop widget window ("mini").
//!
//! Mirrors the key number of every provider plus the live agent state in a
//! small frameless card floating above other windows; clicking it opens the
//! full detail window (`main`).

use std::fs;
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder, Wry};

pub const LABEL: &str = "mini";
const WIN_W: f64 = 320.0;
const WIN_H: f64 = 180.0;

fn pos_path() -> std::path::PathBuf {
    crate::config::config_dir().join("mini-position.json")
}

fn load_saved_pos() -> Option<(i32, i32)> {
    let s = fs::read_to_string(pos_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    Some((v.get("x")?.as_i64()? as i32, v.get("y")?.as_i64()? as i32))
}

pub fn save_pos(x: i32, y: i32) {
    let _ = fs::write(pos_path(), format!("{{\"x\":{},\"y\":{}}}", x, y));
}

/// 判断坐标是否还有一部分落在某个显示器内（避免换屏后窗口跑到屏幕外）。
fn is_visible(app: &AppHandle<Wry>, x: i32, y: i32) -> bool {
    let px = x as f64 + 40.0;
    let py = y as f64 + 24.0;
    app.monitor_from_point(px, py)
        .ok()
        .flatten()
        .is_some()
}

fn default_pos(app: &AppHandle<Wry>) -> (i32, i32) {
    if let Ok(Some(m)) = app.primary_monitor() {
        let scale = m.scale_factor();
        let size = m.size();
        let mpos = m.position();
        let w = (WIN_W * scale) as i32;
        let x = mpos.x + size.width as i32 - w - (18.0 * scale) as i32;
        let y = mpos.y + (96.0 * scale) as i32;
        return (x.max(mpos.x), y.max(mpos.y));
    }
    (40, 80)
}

pub fn create(app: &AppHandle<Wry>) -> Result<(), String> {
    if app.get_webview_window(LABEL).is_some() {
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("mini.html".into()))
        .title("AI 用量悬浮窗")
        .inner_size(WIN_W, WIN_H)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(true)
        .shadow(false)
        .visible(true)
        .build()
        .map_err(|e| e.to_string())?;

    let (x, y) = load_saved_pos()
        .filter(|(x, y)| is_visible(app, *x, *y))
        .unwrap_or_else(|| default_pos(app));
    let _ = win.set_position(PhysicalPosition::new(x, y));
    Ok(())
}

pub fn toggle(app: &AppHandle<Wry>) {
    if let Some(w) = app.get_webview_window(LABEL) {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.show();
            let _ = w.set_always_on_top(true);
        }
    }
}

pub fn hide(app: &AppHandle<Wry>) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.hide();
    }
}