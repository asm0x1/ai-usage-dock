#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod font;
mod history;
mod providers;
mod session;
mod tray;

use std::collections::HashMap;
use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, State, Wry};

#[derive(Default)]
struct AppState {
    overview: Mutex<Option<providers::Overview>>,
    /// provider id -> was below threshold at last check
    alerted: Mutex<HashMap<String, bool>>,
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .manage(session::SessionState::default())
        .invoke_handler(tauri::generate_handler![
            get_overview,
            refresh_now,
            get_config,
            save_config,
            set_manual_value,
            get_config_path,
            open_link,
            push_capture,
            open_wizard,
            close_wizard,
            wizard_goto,
            wizard_status,
            get_captures,
            clear_captures,
            finish_wizard,
            current_wizard_provider
        ])
        .setup(|app| {
            config::debug_log("setup entered");
            config::ensure_created();

            let handle = app.handle().clone();
            tray::initial(&handle);

            // first poll immediately, then poll loop
            let h = handle.clone();
            tauri::async_runtime::spawn(async move {
                do_poll(&h).await;
                loop {
                    let mins = config::load().poll_minutes();
                    tokio::time::sleep(std::time::Duration::from_secs(mins * 60)).await;
                    do_poll(&h).await;
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // keep running in tray; closing the main panel just hides it
                let _ = api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running ai-usage-dock");
}

pub fn toggle_window(app: &AppHandle<Wry>) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
}

pub async fn do_poll(app: &AppHandle<Wry>) {
    let cfg = config::load();
    let reports = providers::poll_all(&cfg).await;
    if !reports.is_empty() {
        history::append_history(&reports);
    }
    let overview = providers::build_overview(&reports, &cfg);
    check_alerts(app, &cfg, &overview);

    if let Some(state) = app.try_state::<AppState>() {
        *state.overview.lock().unwrap() = Some(overview.clone());
    }
    tray::update(app, &overview);
    let _ = app.emit("overview-updated", &overview);
}

fn check_alerts(app: &AppHandle<Wry>, cfg: &config::AppConfig, ov: &providers::Overview) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let mut alerted = state.alerted.lock().unwrap();
    for p in &ov.providers {
        let below = p.remaining_pct.map(|v| v < cfg.alert_threshold_pct());
        if let Some(below) = below {
            let prev = alerted.get(&p.id).copied();
            if below && prev == Some(false) {
                notify(
                    app,
                    &format!("{} 额度紧张", p.name),
                    &format!("剩余 {:.0}%，低于告警线 {:.0}%，注意省着用", p.remaining_pct.unwrap_or(0.0), cfg.alert_threshold_pct()),
                );
            }
            if prev.is_none() && below {
                // don't spam on first poll, but mark it
            }
            alerted.insert(p.id.clone(), below);
        }
    }
}

fn notify(app: &AppHandle<Wry>, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show();
}

// ---------- commands ----------

#[tauri::command]
fn get_overview(state: State<AppState>) -> Option<providers::Overview> {
    state.overview.lock().unwrap().clone()
}

#[tauri::command]
async fn refresh_now(app: AppHandle<Wry>) -> Result<(), String> {
    do_poll(&app).await;
    Ok(())
}

#[tauri::command]
fn get_config() -> config::AppConfig {
    config::load()
}

#[tauri::command]
fn get_config_path() -> String {
    config::config_path().to_string_lossy().into_owned()
}

#[tauri::command]
fn save_config(app: AppHandle<Wry>, cfg: config::AppConfig) -> Result<(), String> {
    config::save(&cfg)?;
    // reset alert baseline when config changes
    if let Some(state) = app.try_state::<AppState>() {
        state.alerted.lock().unwrap().clear();
    }
    tauri::async_runtime::spawn(async move {
        do_poll(&app).await;
    });
    Ok(())
}

#[tauri::command]
fn set_manual_value(
    app: AppHandle<Wry>,
    remaining: Option<f64>,
    total: Option<f64>,
) -> Result<(), String> {
    let mut cfg = config::load();
    let m = cfg.autoclaw_manual.get_or_insert_with(Default::default);
    m.enabled = true;
    m.remaining = remaining;
    m.total = total;
    m.updated_at = Some(history::now_ms());
    config::save(&cfg)?;
    tauri::async_runtime::spawn(async move {
        do_poll(&app).await;
    });
    Ok(())
}

#[tauri::command]
fn open_link(app: AppHandle<Wry>, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

// ---------- login-capture wizard commands ----------

#[tauri::command]
fn current_wizard_provider(window: tauri::Window) -> String {
    window
        .label()
        .trim_start_matches("capture-")
        .to_string()
}

#[tauri::command]
fn push_capture(
    app: AppHandle<Wry>,
    state: State<session::SessionState>,
    provider_id: String,
    item: session::RawCapture,
) {
    session::push_capture(&app, &state, provider_id, item);
}

#[tauri::command]
fn open_wizard(
    app: AppHandle<Wry>,
    state: State<session::SessionState>,
    provider_id: String,
) -> Result<(), String> {
    session::open_wizard(&app, &state, provider_id)
}

#[tauri::command]
fn close_wizard(app: AppHandle<Wry>, provider_id: String) {
    session::close_wizard(&app, &provider_id);
}

#[tauri::command]
fn wizard_goto(app: AppHandle<Wry>, provider_id: String, url: String) -> Result<(), String> {
    session::wizard_goto(&app, &provider_id, url)
}

#[tauri::command]
fn wizard_status(app: AppHandle<Wry>, provider_id: String) -> serde_json::Value {
    session::wizard_status(&app, &provider_id)
}

#[tauri::command]
fn get_captures(
    state: State<session::SessionState>,
    provider_id: String,
) -> Vec<session::CaptureItem> {
    session::get_captures(&state, &provider_id)
}

#[tauri::command]
fn clear_captures(
    app: AppHandle<Wry>,
    state: State<session::SessionState>,
    provider_id: String,
) {
    session::clear_captures(&app, &state, &provider_id);
}

#[tauri::command]
async fn finish_wizard(
    app: AppHandle<Wry>,
    state: State<'_, session::SessionState>,
    provider_id: String,
    item_id: usize,
    remaining_path: String,
    total_path: Option<String>,
    remaining_pct_path: Option<String>,
) -> Result<serde_json::Value, String> {
    session::finish_wizard(
        &app,
        &state,
        provider_id,
        item_id,
        remaining_path,
        total_path,
        remaining_pct_path,
    )
    .await
}
