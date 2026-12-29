#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod config;
mod font;
mod history;
mod mini;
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
            current_wizard_provider,
            get_agent_status,
            install_agent_hook,
            uninstall_agent_hook,
            open_main,
            toggle_mini,
            hide_mini
        ])
        .setup(|app| {
            config::debug_log("setup entered");
            config::ensure_created();

            let handle = app.handle().clone();
            tray::initial(&handle);

            // ── Compact always-on-top desktop widget ─────────────────────
            if let Err(e) = mini::create(&handle) {
                config::debug_log(&format!("mini window create failed: {}", e));
            }

            // ── Capture events emitted by the injected hook inside remote login pages ──
            {
                use tauri::Listener;
                let cap_app = handle.clone();
                handle.listen("aidock-capture", move |event| {
                    let payload = event.payload();
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else {
                        return;
                    };
                    let pid = v
                        .get("providerId")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if pid.is_empty() {
                        return;
                    }
                    let Some(item) = v
                        .get("item")
                        .cloned()
                        .and_then(|it| serde_json::from_value::<session::RawCapture>(it).ok())
                    else {
                        return;
                    };
                    if let Some(state) = cap_app.try_state::<session::SessionState>() {
                        session::push_capture(&cap_app, &state, pid, item);
                    }
                });
            }

            // ── Agent status: UDP listener for the ZCode hook ──────────────
            let udp_app = handle.clone();
            tauri::async_runtime::spawn(async move {
                let addr = ("127.0.0.1", agent::AGENT_UDP_PORT);
                let sock = match tokio::net::UdpSocket::bind(addr).await {
                    Ok(s) => s,
                    Err(e) => {
                        config::debug_log(&format!("agent udp bind {} failed: {}", agent::AGENT_UDP_PORT, e));
                        return;
                    }
                };
                config::debug_log(&format!("agent udp listening on 127.0.0.1:{}", agent::AGENT_UDP_PORT));
                let mut buf = [0u8; 16384];
                loop {
                    match sock.recv_from(&mut buf).await {
                        Ok((n, _)) => {
                            if let Ok(text) = std::str::from_utf8(&buf[..n]) {
                                if agent::ingest(text) {
                                    let _ = udp_app.emit("agent-updated", &agent::status());
                                }
                            }
                        }
                        Err(_) => {
                            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                        }
                    }
                }
            });

            // Periodic ticker: catches stale / idle transitions and pushes updates.
            let tick_app = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut last_sig = String::new();
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                    let st = agent::status();
                    let sig = format!(
                        "{}|{}|{}|{}|{}|{}|{}",
                        st.state, st.tool, st.detail, st.project, st.stale, st.active, st.hook_installed
                    );
                    if sig != last_sig {
                        last_sig = sig;
                        let _ = tick_app.emit("agent-updated", &st);
                    }
                }
            });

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
            let label = window.label();
            if label == mini::LABEL {
                match event {
                    tauri::WindowEvent::Moved(pos) => {
                        mini::save_pos(pos.x, pos.y);
                    }
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        // closing the floating widget only hides it
                        api.prevent_close();
                        let _ = window.hide();
                    }
                    _ => {}
                }
                return;
            }
            if label != "main" {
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

// ---------- floating widget commands ----------

#[tauri::command]
fn open_main(app: AppHandle<Wry>) -> Result<(), String> {
    let w = app
        .get_webview_window("main")
        .ok_or_else(|| "主窗口不存在".to_string())?;
    let _ = w.unminimize();
    w.show().map_err(|e| e.to_string())?;
    w.set_focus().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn toggle_mini(app: AppHandle<Wry>) {
    mini::toggle(&app);
}

#[tauri::command]
fn hide_mini(app: AppHandle<Wry>) {
    mini::hide(&app);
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
async fn open_wizard(
    app: AppHandle<Wry>,
    state: State<'_, session::SessionState>,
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

// ---------- agent status commands ----------

#[tauri::command]
fn get_agent_status() -> agent::AgentStatus {
    agent::status()
}

#[tauri::command]
fn install_agent_hook(app: AppHandle<Wry>) -> Result<agent::HookInfo, String> {
    let info = agent::install_hook()?;
    let _ = app.emit("agent-updated", &agent::status());
    Ok(info)
}

#[tauri::command]
fn uninstall_agent_hook(app: AppHandle<Wry>) -> Result<agent::HookInfo, String> {
    let info = agent::uninstall_hook()?;
    let _ = app.emit("agent-updated", &agent::status());
    Ok(info)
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
