//! In-app login + automatic capture wizard for providers without official APIs.
//!
//! Flow:
//!   1. `open_wizard` opens a real browser window at the provider's login page with
//!      an initialization script that hooks `fetch` and `XMLHttpRequest`.
//!   2. Captured JSON responses are sent to Rust, where `analyze` discovers numeric
//!      fields and ranks them by keyword heuristics.
//!   3. A companion capture panel shows the candidates; the user picks the field
//!      representing remaining credits and clicks "finish".
//!   4. `finish_wizard` reads the persistent WebView cookie jar (including HttpOnly),
//!      writes url/headers/paths into config.json and closes the wizard windows.
//!      Regular polling then uses the existing native HTTP probe.

use crate::config::{self, AppConfig, HttpProbeConfig};
use crate::history::now_ms;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};
use url::Url;

pub const PROVIDERS: [&str; 2] = ["workbuddy", "autoclaw"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawCapture {
    pub url: String,
    pub method: String,
    pub status: u16,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub request_body: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldCandidate {
    pub path: String,
    pub value: f64,
    pub role: String,
    pub score: i32,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureItem {
    pub id: usize,
    pub provider_id: String,
    pub url: String,
    pub method: String,
    pub status: u16,
    pub captured_at: i64,
    pub candidates: Vec<FieldCandidate>,
    pub request_body: Option<String>,
    pub preview: String,
}

#[derive(Default)]
pub struct SessionState {
    pub captures: Mutex<HashMap<String, Vec<CaptureItem>>>,
    pub next_id: AtomicUsize,
}

impl SessionState {
    fn push(&self, item: CaptureItem) -> Vec<CaptureItem> {
        let mut map = self.captures.lock().unwrap();
        let list = map.entry(item.provider_id.clone()).or_default();
        // dedupe identical response from repeated polls
        if list.iter().any(|x| x.url == item.url && x.status == item.status && x.preview == item.preview) {
            return list.clone();
        }
        list.insert(0, item);
        if list.len() > 40 {
            list.truncate(40);
        }
        list.clone()
    }
}

pub fn default_login_url(provider_id: &str) -> &'static str {
    match provider_id {
        "workbuddy" => "https://www.workbuddy.cn/",
        "autoclaw" => "https://autoclaw.zhipuai.cn/",
        _ => "https://www.workbuddy.cn/",
    }
}

pub fn default_usage_url(provider_id: &str) -> &'static str {
    match provider_id {
        "workbuddy" => "https://www.workbuddy.cn/",
        "autoclaw" => "https://autoclaw.zhipuai.cn/",
        _ => "https://www.workbuddy.cn/",
    }
}

pub fn provider_label(provider_id: &str) -> &'static str {
    match provider_id {
        "workbuddy" => "WorkBuddy",
        "autoclaw" => "AutoClaw",
        _ => "AI 工具",
    }
}

fn wizard_label(provider_id: &str) -> String {
    format!("wizard-{}", provider_id)
}

fn panel_label(provider_id: &str) -> String {
    format!("capture-{}", provider_id)
}

/// JS injected before any page script in the login WebView.
/// Hooks fetch/XHR, buffers results and forwards them to Rust via Tauri IPC.
fn inject_script(provider_id: &str) -> String {
    let template = r##"
(() => {
  const PID = "__PID__";
  const queue = (window.__AIDOCK_Q__ = window.__AIDOCK_Q__ || []);
  const seen = new Set();
  function send(item) {
    const t = window.__TAURI_INTERNALS__;
    if (t && typeof t.invoke === 'function') {
      t.invoke('push_capture', { providerId: PID, item }).catch(() => {});
    } else {
      queue.push(item);
      if (queue.length > 50) queue.shift();
    }
  }
  setInterval(() => {
    const t = window.__TAURI_INTERNALS__;
    if (!t || typeof t.invoke !== 'function') return;
    while (queue.length) {
      const it = queue.shift();
      t.invoke('push_capture', { providerId: PID, item: it }).catch(() => {});
    }
  }, 700);
  function isInternal(u) {
    return !u || /^tauri:|^http:\/\/tauri\.localhost|^https:\/\/tauri\.localhost|__TAURI_IPC|__TAURI_INTERNALS|^ipc:\/\//i.test(u);
  }
  function handle(url, method, status, text, reqBody) {
    if (isInternal(url) || !text || text.length > 150000) return;
    const key = String(status) + '|' + url + '|' + text.length + '|' + text.slice(0, 120);
    if (seen.has(key)) return;
    seen.add(key);
    if (seen.size > 200) seen.clear();
    try { JSON.parse(text); } catch (e) { return; }
    send({ url: String(url), method: String(method || 'GET').toUpperCase(),
           status: Number(status) || 0, body: text,
           request_body: typeof reqBody === 'string' ? reqBody.slice(0, 4096) : null });
  }
  const origFetch = window.fetch;
  if (origFetch) {
    window.fetch = function (input, init) {
      const url = typeof input === 'string' ? input : (input && input.url) || '';
      const method = (init && init.method) || (input && input.method) || 'GET';
      const reqBody = init && init.body && typeof init.body === 'string' ? init.body : null;
      return origFetch.apply(this, arguments).then((resp) => {
        try {
          const ct = (resp.headers && resp.headers.get('content-type')) || '';
          if (ct.indexOf('json') >= 0 || ct.indexOf('javascript') >= 0) {
            const clone = resp.clone();
            clone.text().then((t) => handle(url, method, resp.status, t, reqBody)).catch(() => {});
          }
        } catch (e) {}
        return resp;
      });
    };
  }
  const origOpen = XMLHttpRequest.prototype.open;
  const origSend = XMLHttpRequest.prototype.send;
  if (origOpen && origSend) {
    XMLHttpRequest.prototype.open = function (m, u) {
      this.__aidock = { method: m, url: String(u) };
      return origOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function (body) {
      const meta = this.__aidock || {};
      this.addEventListener('load', () => {
        try {
          const ct = this.getResponseHeader('content-type') || '';
          if (ct.indexOf('json') >= 0 || this.responseType === 'json') {
            const text = typeof this.responseText === 'string' && this.responseText
              ? this.responseText : (this.response ? JSON.stringify(this.response) : '');
            handle(meta.url, meta.method, this.status, text,
                   typeof body === 'string' ? body : null);
          }
        } catch (e) {}
      });
      return origSend.apply(this, arguments);
    };
  }
})();
"##;
    template.replace("__PID__", provider_id)
}

/// Rank numeric leaf fields in an arbitrary JSON response.
fn discover_fields(v: &serde_json::Value) -> Vec<FieldCandidate> {
    let mut out: Vec<FieldCandidate> = Vec::new();
    walk(v, "", 0, &mut out);
    out.sort_by(|a, b| b.score.cmp(&a.score).then(a.path.cmp(&b.path)));
    out.truncate(30);
    out
}

fn walk(v: &serde_json::Value, prefix: &str, depth: usize, out: &mut Vec<FieldCandidate>) {
    if depth > 7 {
        return;
    }
    match v {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{}.{}", prefix, k)
                };
                if child.is_object() || child.is_array() {
                    walk(child, &path, depth + 1, out);
                } else if let Some((value, suffix)) = leaf_number(child) {
                    let (role, score) = score_field(k, &path, value, suffix);
                    if score > 0 {
                        out.push(FieldCandidate {
                            path,
                            value,
                            role,
                            score,
                            key: k.clone(),
                        });
                    }
                }
            }
        }
        serde_json::Value::Array(arr) => {
            // Avoid scanning huge arrays of unrelated records
            for (i, child) in arr.iter().take(25).enumerate() {
                let path = format!("{}[{}]", prefix, i);
                if child.is_object() || child.is_array() {
                    walk(child, &path, depth + 1, out);
                } else if let Some((value, suffix)) = leaf_number(child) {
                    let key = prefix.rsplit('.').next().unwrap_or(prefix).to_string();
                    let (role, score) = score_field(&key, &path, value, suffix);
                    if score > 0 {
                        out.push(FieldCandidate {
                            path,
                            value,
                            role,
                            score,
                            key,
                        });
                    }
                }
            }
        }
        _ => {}
    }
}

fn leaf_number(v: &serde_json::Value) -> Option<(f64, bool)> {
    match v {
        serde_json::Value::Number(n) => n.as_f64().map(|x| (x, false)),
        serde_json::Value::String(s) => {
            let t = s.trim();
            let pct = t.ends_with('%');
            let t = t.trim_end_matches('%').replace(',', "");
            t.parse::<f64>().ok().map(|x| (x, pct))
        }
        _ => None,
    }
}

fn score_field(key: &str, path: &str, value: f64, had_pct_sign: bool) -> (String, i32) {
    let k = key.to_lowercase();
    let p = path.to_lowercase();
    let bad = ["timestamp", "created", "updated", "expire", "user_id", "userid",
        "order_id", "trace", "request_id", "page", "pagesize", "page_size",
        "version", "status_code", "errcode", "errno", "code", "httpstatus",
        "times", "duration", "latency", "ms", "year", "month", "day"];
    if bad.iter().any(|b| k.contains(b)) {
        return ("ignore".into(), 0);
    }
    let remaining_kw = ["remain", "left", "avail", "balance", "credit", "point",
        "surplus", "rest", "剩余", "可用", "余额", "积分", "额度", "点数"];
    let total_kw = ["total", "limit", "max", "cap", "quota", "总量", "总额", "上限", "配额"];
    let used_kw = ["used", "consume", "spend", "cost", "usage", "已用", "消耗", "使用"];
    let pct_kw = ["pct", "percent", "ratio", "rate", "百分比", "比例"];

    let role: &str;
    let mut score = 0;
    if had_pct_sign {
        score += 6;
    }
    if remaining_kw.iter().any(|w| k.contains(w)) || remaining_kw.iter().any(|w| p.contains(w) && k.len() < 12) {
        role = "remaining";
        score += 8;
    } else if pct_kw.iter().any(|w| k.contains(w)) || had_pct_sign {
        role = "pct";
        score += 6;
    } else if total_kw.iter().any(|w| k.contains(w)) {
        role = "total";
        score += 5;
    } else if used_kw.iter().any(|w| k.contains(w)) {
        role = "used";
        score += 3;
    } else {
        return ("other".into(), 0);
    }

    if value > 0.0 && value <= 1_000_000_000.0 {
        score += 3;
    }
    if role == "pct" && (0.0..=100.0).contains(&value) {
        score += 3;
    }
    // Prefer top-level / shallow fields
    let depth = path.matches('.').count() + path.matches('[').count();
    score -= (depth as i32).min(5);
    (role.into(), score)
}

pub fn analyze(provider_id: &str, raw: &RawCapture) -> Option<CaptureItem> {
    if !PROVIDERS.contains(&provider_id) {
        return None;
    }
    if is_internal_url(&raw.url) || raw.body.len() > 150_000 {
        return None;
    }
    let body: serde_json::Value = serde_json::from_str(&raw.body).ok()?;
    let candidates = discover_fields(&body);
    if candidates.is_empty() {
        return None;
    }
    let preview: String = raw.body.chars().take(360).collect();
    Some(CaptureItem {
        id: 0,
        provider_id: provider_id.into(),
        url: raw.url.clone(),
        method: raw.method.clone(),
        status: raw.status,
        captured_at: now_ms(),
        candidates,
        request_body: raw.request_body.clone(),
        preview,
    })
}

fn is_internal_url(u: &str) -> bool {
    let lower = u.to_ascii_lowercase();
    u.is_empty()
        || lower.starts_with("tauri:")
        || lower.starts_with("ipc://")
        || lower.contains("tauri.localhost")
        || lower.contains("__tauri_ipc")
        || lower.contains("__tauri_internals")
}

pub fn push_capture(app: &AppHandle<Wry>, state: &SessionState, provider_id: String, raw: RawCapture) {
    let Some(mut item) = analyze(&provider_id, &raw) else {
        return;
    };
    item.id = state.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    let items = state.push(item);
    let _ = app.emit(
        "capture-updated",
        serde_json::json!({ "providerId": provider_id, "items": items }),
    );
}

pub fn get_captures(state: &SessionState, provider_id: &str) -> Vec<CaptureItem> {
    state
        .captures
        .lock()
        .unwrap()
        .get(provider_id)
        .cloned()
        .unwrap_or_default()
}

pub fn clear_captures(app: &AppHandle<Wry>, state: &SessionState, provider_id: &str) {
    state.captures.lock().unwrap().remove(provider_id);
    let _ = app.emit(
        "capture-updated",
        serde_json::json!({ "providerId": provider_id, "items": [] }),
    );
}

#[cfg(target_os = "macos")]
fn store_identifier(provider_id: &str) -> [u8; 16] {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in provider_id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&h.to_le_bytes());
    h = h.wrapping_mul(0x100000001b3) ^ 0x9e3779b97f4a7c15;
    out[8..].copy_from_slice(&h.to_le_bytes());
    out
}

fn create_login_window(app: &AppHandle<Wry>, provider_id: &str, url: &str) -> Result<(), String> {
    let label = wizard_label(provider_id);
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    let external = Url::parse(url).map_err(|e| format!("登录地址无效: {}", e))?;
    let profile = provider_id.to_string();

    let make = |data_dir: bool| -> Result<WebviewWindow<Wry>, String> {
        let mut b = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(external.clone()))
            .title(format!("连接 {} · 账号登录", provider_label(provider_id)))
            .inner_size(1020.0, 740.0)
            .center()
            .resizable(true)
            .initialization_script(inject_script(provider_id));
        #[cfg(target_os = "windows")]
        if data_dir {
            b = b.data_directory(config::config_dir().join("profiles").join(&profile));
        }
        #[cfg(target_os = "macos")]
        if data_dir {
            b = b.data_store_identifier(store_identifier(&profile));
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let _ = (data_dir, &profile);
        b.build().map_err(|e| e.to_string())
    };

    // Prefer an isolated profile; fall back to shared app profile if the platform rejects it.
    match make(true) {
        Ok(_) => {}
        Err(_) => {
            make(false)?;
        }
    }
    Ok(())
}

fn create_panel_window(app: &AppHandle<Wry>, provider_id: &str) -> Result<(), String> {
    let label = panel_label(provider_id);
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    let (x, y) = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let scale = m.scale_factor();
            let size = m.size();
            let lw = size.width as f64 / scale;
            let lh = size.height as f64 / scale;
            ((lw - 445.0).max(20.0), (lh - 700.0).max(20.0).min(60.0))
        })
        .unwrap_or((980.0, 60.0));

    WebviewWindowBuilder::new(
        app,
        &label,
        WebviewUrl::App("capture.html".into()),
    )
    .title(format!("{} · 连接助手", provider_label(provider_id)))
    .inner_size(430.0, 680.0)
    .position(x, y)
    .resizable(true)
    .always_on_top(true)
    .build()
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn open_wizard(app: &AppHandle<Wry>, state: &SessionState, provider_id: String) -> Result<(), String> {
    if !PROVIDERS.contains(&provider_id.as_str()) {
        return Err("不支持的工具体验".into());
    }
    let cfg = config::load();
    let probe = match provider_id.as_str() {
        "workbuddy" => cfg.workbuddy.as_ref(),
        _ => cfg.autoclaw.as_ref(),
    };
    let login_url = probe
        .and_then(|p| p.login_url.as_deref())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| default_login_url(&provider_id))
        .to_string();

    config::debug_log(&format!("open_wizard {} url={}", provider_id, login_url));
    clear_captures(app, state, &provider_id);
    create_login_window(app, &provider_id, &login_url)?;
    config::debug_log(&format!("login window created {}", provider_id));
    create_panel_window(app, &provider_id)?;
    config::debug_log(&format!("panel window created {}", provider_id));
    Ok(())
}

pub fn close_wizard(app: &AppHandle<Wry>, provider_id: &str) {
    for label in [wizard_label(provider_id), panel_label(provider_id)] {
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.close();
        }
    }
}

pub fn wizard_goto(app: &AppHandle<Wry>, provider_id: &str, url: String) -> Result<(), String> {
    let parsed = Url::parse(&url).map_err(|e| format!("地址无效: {}", e))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("仅支持 http/https 地址".into());
    }
    let win = app
        .get_webview_window(&wizard_label(provider_id))
        .ok_or_else(|| "登录窗口未打开".to_string())?;
    win.navigate(parsed).map_err(|e| e.to_string())
}

pub fn wizard_status(app: &AppHandle<Wry>, provider_id: &str) -> serde_json::Value {
    let open = app.get_webview_window(&wizard_label(provider_id)).is_some();
    let url = app
        .get_webview_window(&wizard_label(provider_id))
        .and_then(|w| w.url().ok())
        .map(|u| u.to_string())
        .unwrap_or_default();
    serde_json::json!({ "open": open, "url": url, "usageUrl": default_usage_url(provider_id) })
}

/// Collect cookies from the persistent WebView jar (includes HttpOnly & Secure).
/// Must be called from an async Tauri command to avoid the WebView2 deadlock.
fn collect_cookies(win: &WebviewWindow<Wry>, origins: &[String]) -> String {
    fn add(
        pairs: &mut Vec<(String, String)>,
        seen: &mut HashSet<String>,
        name: String,
        value: String,
    ) {
        if !name.is_empty() && seen.insert(name.clone()) {
            pairs.push((name, value));
        }
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for origin in origins {
        if let Ok(url) = Url::parse(origin) {
            if url.scheme() != "http" && url.scheme() != "https" {
                continue;
            }
            if let Ok(cookies) = win.cookies_for_url(url.clone()) {
                for c in cookies {
                    add(&mut pairs, &mut seen, c.name().to_string(), c.value().to_string());
                }
            }
        }
    }

    if pairs.is_empty() {
        if let Ok(cookies) = win.cookies() {
            let hosts: Vec<String> = origins
                .iter()
                .filter_map(|o| Url::parse(o).ok())
                .filter_map(|u| u.host_str().map(|s| s.to_string()))
                .collect();
            for c in cookies {
                let domain = c.domain().unwrap_or("").trim_start_matches('.').to_lowercase();
                if hosts.iter().any(|h| domain == *h || domain.ends_with(&format!(".{}", h))) {
                    add(&mut pairs, &mut seen, c.name().to_string(), c.value().to_string());
                }
            }
        }
    }

    pairs
        .into_iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join("; ")
}

fn origin_of(url: &str, fallback: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| u.origin().ascii_serialization().into())
        .unwrap_or_else(|| fallback.to_string())
}

pub async fn finish_wizard(
    app: &AppHandle<Wry>,
    state: &SessionState,
    provider_id: String,
    item_id: usize,
    remaining_path: String,
    total_path: Option<String>,
    remaining_pct_path: Option<String>,
) -> Result<serde_json::Value, String> {
    if !PROVIDERS.contains(&provider_id.as_str()) {
        return Err("不支持的工具".into());
    }
    let items = get_captures(state, &provider_id);
    let item = items
        .iter()
        .find(|i| i.id == item_id)
        .ok_or_else(|| "找不到选中的捕获记录，请重新捕获".to_string())?
        .clone();
    let remaining_path = remaining_path.trim().to_string();
    if remaining_path.is_empty() {
        return Err("请选择剩余积分字段".into());
    }
    let win = app
        .get_webview_window(&wizard_label(&provider_id))
        .ok_or_else(|| "登录窗口已关闭，请重新连接".to_string())?;

    let login_origin = win
        .url()
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default();
    let api_origin = origin_of(&item.url, &login_origin);
    let mut origins = Vec::new();
    for o in [api_origin, login_origin, default_login_url(&provider_id).to_string()] {
        if !o.is_empty() && !origins.contains(&o) {
            origins.push(o);
        }
    }
    let cookie = collect_cookies(&win, &origins);
    if cookie.is_empty() {
        return Err("没有读取到登录态：请先在弹出的浏览器窗口里完成登录，再打开用量/套餐页面".into());
    }

    let mut cfg: AppConfig = config::load();
    let probe: &mut HttpProbeConfig = match provider_id.as_str() {
        "workbuddy" => cfg.workbuddy.get_or_insert_with(|| HttpProbeConfig {
            name: Some("WorkBuddy".into()),
            unit_label: Some("积分".into()),
            ..Default::default()
        }),
        _ => cfg.autoclaw.get_or_insert_with(|| HttpProbeConfig {
            name: Some("AutoClaw".into()),
            unit_label: Some("积分".into()),
            ..Default::default()
        }),
    };
    probe.enabled = true;
    probe.url = item.url.clone();
    probe.method = Some(item.method.clone());
    probe.body_template = item.request_body.clone();
    probe.remaining_path = Some(remaining_path);
    probe.total_path = total_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    probe.remaining_pct_path = remaining_pct_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    probe.headers.clear();
    if item.method.eq_ignore_ascii_case("POST") {
        probe.headers.insert("Content-Type".into(), "application/json".into());
    }
    probe.headers.insert("Cookie".into(), cookie);
    probe.capture_mode = Some("session".into());
    probe.session_profile = Some(provider_id.clone());
    probe.session_updated_at = Some(now_ms());
    probe.note = Some("已通过应用内登录向导自动捕获".into());

    let result = serde_json::json!({
        "ok": true,
        "url": item.url,
        "remainingPath": probe.remaining_path,
        "cookieCount": probe.headers.get("Cookie").map(|c| c.split(';').count()).unwrap_or(0)
    });
    config::save(&cfg)?;
    close_wizard(app, &provider_id);
    let _ = app.emit("wizard-finished", serde_json::json!({ "providerId": provider_id }));
    Ok(result)
}

