//! In-app login + automatic capture wizard for providers without official APIs.
//!
//! Flow:
//!   1. `open_wizard` opens a real browser window at the provider's login page with
//!      an initialization script that hooks `fetch` and `XMLHttpRequest`.
//!   2. Captured JSON responses are sent to Rust, where `analyze` discovers numeric
//!      fields and ranks them by keyword heuristics.
//!   3. A companion capture panel shows the candidates; the user picks the field
//!      representing remaining credits and clicks "finish".
//!   4. `finish_wizard` reads the persistent WebView cookie jar (including HttpOnly)
//!      AND replays the exact browser request headers captured from the page
//!      (User-Agent, x-client-*, Origin, Referer ...). The captured request is
//!      verified once before saving, then url/headers/paths go into config.json.
//!      Regular polling then uses the existing native HTTP probe.
//!
//! Also hosts the `deepseek_web` provider: it captures the `Authorization: Bearer`
//! header from platform.deepseek.com API requests, which is what the today's
//! request / token usage endpoints need.

use crate::config::{self, AppConfig, HttpProbeConfig};
use crate::history::now_ms;
use crate::providers::{deepseek, http_probe};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};
use url::Url;

pub const PROVIDERS: [&str; 3] = ["workbuddy", "autoclaw", "deepseek_web"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawCapture {
    pub url: String,
    pub method: String,
    pub status: u16,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub request_body: Option<String>,
    /// Request headers set by the page's JS (fetch headers / XHR setRequestHeader).
    #[serde(default)]
    pub request_headers: Option<HashMap<String, String>>,
    /// navigator.userAgent of the login WebView (WorkBuddy binds the session to it).
    #[serde(default)]
    pub ua: Option<String>,
    /// Page URL where the request was made (used as Referer).
    #[serde(default)]
    pub page_url: Option<String>,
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
    // Internal only: never sent to the capture panel over IPC.
    #[serde(skip)]
    pub request_headers: Option<HashMap<String, String>>,
    #[serde(skip)]
    pub ua: Option<String>,
    #[serde(skip)]
    pub page_url: Option<String>,
    #[serde(skip)]
    pub auth_token: Option<String>,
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
        if list
            .iter()
            .any(|x| x.url == item.url && x.status == item.status && x.preview == item.preview)
        {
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
        "deepseek_web" => "https://platform.deepseek.com/usage",
        _ => "https://www.workbuddy.cn/",
    }
}

pub fn default_usage_url(provider_id: &str) -> &'static str {
    match provider_id {
        "workbuddy" => "https://www.workbuddy.cn/",
        "autoclaw" => "https://autoclaw.zhipuai.cn/",
        "deepseek_web" => "https://platform.deepseek.com/usage",
        _ => "https://www.workbuddy.cn/",
    }
}

pub fn provider_label(provider_id: &str) -> &'static str {
    match provider_id {
        "workbuddy" => "WorkBuddy",
        "autoclaw" => "AutoClaw",
        "deepseek_web" => "DeepSeek",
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
/// Hooks fetch/XHR, buffers results (including the request headers the page set)
/// and forwards them to Rust via Tauri IPC.
fn inject_script(provider_id: &str) -> String {
    let template = r##"
(() => {
  const PID = "__PID__";
  const queue = (window.__AIDOCK_Q__ = window.__AIDOCK_Q__ || []);
  const seen = new Set();
  function send(item) {
    // Remote pages cannot call app commands directly (Tauri ACL), so the
    // injected hook emits a core event which the Rust side listens for.
    const t = window.__TAURI_INTERNALS__;
    if (t && typeof t.invoke === 'function') {
      try {
        const p = t.invoke('plugin:event|emit', {
          event: 'aidock-capture',
          payload: { providerId: PID, item }
        });
        if (p && typeof p.catch === 'function') {
          p.catch(() => { queue.push(item); if (queue.length > 50) queue.shift(); });
        }
      } catch (e) {
        queue.push(item);
        if (queue.length > 50) queue.shift();
      }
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
      t.invoke('plugin:event|emit', {
        event: 'aidock-capture',
        payload: { providerId: PID, item: it }
      }).catch(() => {});
    }
  }, 700);
  function isInternal(u) {
    return !u || /^tauri:|^http:\/\/tauri\.localhost|^https:\/\/tauri\.localhost|__TAURI_IPC|__TAURI_INTERNALS|^ipc:\/\//i.test(u);
  }
  function absUrl(u) {
    try { return new URL(String(u), location.href).href; } catch (e) { return String(u || ''); }
  }
  function normHeaders(h) {
    const out = {};
    if (!h) return out;
    try {
      if (typeof Headers !== 'undefined' && h instanceof Headers) {
        h.forEach((v, k) => { out[k] = v; });
      } else if (Array.isArray(h)) {
        h.forEach((p) => { if (p && p.length >= 2) out[String(p[0])] = String(p[1]); });
      } else if (typeof h === 'object') {
        Object.keys(h).forEach((k) => { try { out[k] = String(h[k]); } catch (e) {} });
      }
    } catch (e) {}
    return out;
  }
  function mergeHeaders(a, b) {
    const out = {};
    Object.keys(a || {}).forEach((k) => { out[k] = a[k]; });
    Object.keys(b || {}).forEach((k) => {
      // drop any existing key that differs only by case
      Object.keys(out).forEach((ek) => { if (ek.toLowerCase() === k.toLowerCase() && ek !== k) delete out[ek]; });
      out[k] = b[k];
    });
    return out;
  }
  function hasBearer(hdrs) {
    try {
      return Object.keys(hdrs || {}).some((k) => k.toLowerCase() === 'authorization'
        && /^Bearer\s+\S+/i.test(String(hdrs[k] || '').trim()));
    } catch (e) { return false; }
  }
  function handle(url, method, status, text, reqBody, reqHeaders) {
    const full = absUrl(url);
    if (isInternal(full)) return;
    if (!text || text.length > 150000) return;
    const hdrs = reqHeaders || {};
    const key = String(status) + '|' + full + '|' + text.length + '|' + text.slice(0, 120);
    if (seen.has(key)) return;
    seen.add(key);
    if (seen.size > 200) seen.clear();
    let isJson = (() => { try { JSON.parse(text); return true; } catch (e) { return false; } })();
    if (!isJson && !(PID === 'deepseek_web' && hasBearer(hdrs))) return;
    send({
      url: full,
      method: String(method || 'GET').toUpperCase(),
      status: Number(status) || 0,
      body: isJson ? text : '',
      request_body: typeof reqBody === 'string' ? reqBody.slice(0, 4096) : null,
      request_headers: hdrs,
      ua: navigator.userAgent,
      page_url: location.href
    });
  }
  const origFetch = window.fetch;
  if (origFetch) {
    let fetchImpl = origFetch;
    let inHook = false;
    const wrappedFetch = function (input, init) {
      const url = typeof input === 'string' ? input : (input && input.url) || '';
      const method = (init && init.method) || (input && input.method) || 'GET';
      const reqBody = init && init.body && typeof init.body === 'string' ? init.body : null;
      let hdrs = {};
      try {
        if (input && typeof input !== 'string' && input.headers) hdrs = normHeaders(input.headers);
        if (init && init.headers) hdrs = mergeHeaders(hdrs, normHeaders(init.headers));
      } catch (e) {}
      let p;
      if (inHook) {
        p = origFetch.apply(this, arguments);
      } else {
        inHook = true;
        try { p = (fetchImpl || origFetch).apply(this, arguments); } finally { inHook = false; }
      }
      if (!p || typeof p.then !== 'function') return p;
      return p.then((resp) => {
        try {
          const ct = (resp.headers && resp.headers.get('content-type')) || '';
          if (ct.indexOf('json') >= 0 || ct.indexOf('javascript') >= 0) {
            const clone = resp.clone();
            clone.text().then((t) => handle(url, method, resp.status, t, reqBody, hdrs)).catch(() => {});
          }
        } catch (e) {}
        return resp;
      });
    };
    // Keep our wrapper visible even if the page later reassigns window.fetch:
    // subsequent wrappers are composed underneath instead of replacing us.
    let installed = false;
    try {
      Object.defineProperty(window, 'fetch', {
        configurable: true,
        enumerable: true,
        get() { return wrappedFetch; },
        set(v) { if (typeof v === 'function' && v !== wrappedFetch) fetchImpl = v; }
      });
      installed = window.fetch === wrappedFetch;
    } catch (e) {}
    if (!installed) {
      try {
        window.fetch = function () { return wrappedFetch.apply(this, arguments); };
      } catch (e) {}
    }
  }
  const origOpen = XMLHttpRequest.prototype.open;
  const origSend = XMLHttpRequest.prototype.send;
  const origSetHeader = XMLHttpRequest.prototype.setRequestHeader;
  if (origOpen && origSend) {
    XMLHttpRequest.prototype.open = function (m, u) {
      this.__aidock = { method: m, url: String(u), headers: {} };
      return origOpen.apply(this, arguments);
    };
    if (origSetHeader) {
      XMLHttpRequest.prototype.setRequestHeader = function (k, v) {
        try {
          if (this.__aidock && this.__aidock.headers) this.__aidock.headers[String(k)] = String(v);
        } catch (e) {}
        return origSetHeader.apply(this, arguments);
      };
    }
    XMLHttpRequest.prototype.send = function (body) {
      const meta = this.__aidock || {};
      this.addEventListener('load', () => {
        try {
          const ct = this.getResponseHeader('content-type') || '';
          if (ct.indexOf('json') >= 0 || this.responseType === 'json') {
            const text = typeof this.responseText === 'string' && this.responseText
              ? this.responseText : (this.response ? JSON.stringify(this.response) : '');
            handle(meta.url, meta.method, this.status, text,
                   typeof body === 'string' ? body : null, meta.headers || {});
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
    if is_internal_url(&raw.url) {
        return None;
    }

    // DeepSeek platform: only care about the Bearer token from the request headers.
    if provider_id == "deepseek_web" {
        let token = raw
            .request_headers
            .as_ref()
            .and_then(|h| find_bearer(h))
            .or_else(|| raw.request_body.as_deref().and_then(extract_bearer_from_body));
        let token = token?;
        let masked = mask_token(&token);
        return Some(CaptureItem {
            id: 0,
            provider_id: provider_id.into(),
            url: raw.url.clone(),
            method: raw.method.clone(),
            status: raw.status,
            captured_at: now_ms(),
            candidates: vec![],
            request_body: None,
            preview: format!("已捕获 DeepSeek 平台登录态（{}）", masked),
            request_headers: raw.request_headers.clone(),
            ua: raw.ua.clone(),
            page_url: raw.page_url.clone(),
            auth_token: Some(token),
        });
    }

    if raw.body.len() > 150_000 {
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
        request_headers: raw.request_headers.clone(),
        ua: raw.ua.clone(),
        page_url: raw.page_url.clone(),
        auth_token: None,
    })
}

fn find_bearer(h: &HashMap<String, String>) -> Option<String> {
    for (k, v) in h {
        if k.eq_ignore_ascii_case("authorization") {
            let t = v.trim();
            if let Some(rest) = t.strip_prefix("Bearer ").or_else(|| t.strip_prefix("bearer ")) {
                let tok = rest.trim();
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
        }
    }
    None
}

fn extract_bearer_from_body(body: &str) -> Option<String> {
    // Some pages put the bearer in the request body (e.g. {"token":"..."} or "Bearer xxx").
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        for key in ["token", "access_token", "authorization"] {
            if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
                let t = s.trim().trim_start_matches("Bearer ").trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    let idx = body.find("Bearer ");
    if let Some(i) = idx {
        let rest = &body[i + 7..];
        let tok: String = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'' && *c != ',')
            .collect();
        if !tok.is_empty() {
            return Some(tok);
        }
    }
    None
}

fn mask_token(tok: &str) -> String {
    let chars: Vec<char> = tok.chars().collect();
    if chars.len() <= 12 {
        return "已隐藏".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{}…{}", head, tail)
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
        Err(e) => {
            config::debug_log(&format!("login window isolated profile failed: {}", e));
            make(false).map_err(|e2| {
                config::debug_log(&format!("login window shared profile failed: {}", e2));
                e2
            })?;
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

    WebviewWindowBuilder::new(app, &label, WebviewUrl::App("capture.html".into()))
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
        return Err("不支持的工具".into());
    }
    let cfg = config::load();
    let probe = match provider_id.as_str() {
        "workbuddy" => cfg.workbuddy.as_ref(),
        "autoclaw" => cfg.autoclaw.as_ref(),
        _ => None,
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

    // Fallback (and a safety net when the URL-scoped query returns nothing useful):
    // take every cookie in the jar whose domain matches one of the origins.
    {
        if let Ok(cookies) = win.cookies() {
            let hosts: Vec<String> = origins
                .iter()
                .filter_map(|o| Url::parse(o).ok())
                .filter_map(|u| u.host_str().map(|s| s.to_string()))
                .collect();
            for c in cookies {
                let domain = c.domain().unwrap_or("").trim_start_matches('.').to_lowercase();
                if hosts
                    .iter()
                    .any(|h| domain == *h || h.ends_with(&format!(".{}", domain)) || domain.ends_with(&format!(".{}", h)))
                {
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

fn set_header(map: &mut HashMap<String, String>, key: &str, value: &str) {
    if let Some(existing) = map.keys().find(|k| k.eq_ignore_ascii_case(key)).cloned() {
        map.remove(&existing);
    }
    map.insert(key.to_string(), value.to_string());
}

/// Headers reqwest manages itself or that the browser adds automatically
/// (we re-add the ones the server cares about from the captured UA / page URL).
fn is_hop_or_browser_header(lower: &str) -> bool {
    matches!(
        lower,
        "cookie"
            | "host"
            | "connection"
            | "content-length"
            | "accept-encoding"
            | "transfer-encoding"
            | "keep-alive"
            | "upgrade"
            | "te"
            | "trailer"
            | "proxy-connection"
            | "proxy-authorization"
            | "origin"
            | "referer"
    ) || lower.starts_with(':')
        || lower.starts_with("sec-")
}

/// Rebuild the browser request headers captured from the page:
/// page-set headers (x-client-*, accept, authorization ...) + the exact UA of the
/// login WebView + Origin/Referer. WorkBuddy rejects a session replayed with a
/// different UA ("invalid_token"), so this is what makes session polling work.
pub fn build_session_headers(
    item: &CaptureItem,
    cookie: &str,
    api_url: &str,
    login_origin: &str,
    method: &str,
    existing: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    if let Some(hdrs) = item.request_headers.as_ref() {
        for (k, v) in hdrs {
            let lower = k.to_ascii_lowercase();
            let val = v.trim();
            if val.is_empty() || val.starts_with('<') || is_hop_or_browser_header(&lower) {
                continue;
            }
            set_header(&mut out, k, val);
        }
    }
    let api_origin = origin_of(api_url, login_origin);
    let ua = item
        .ua
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.starts_with('<'))
        .unwrap_or(http_probe::DEFAULT_WEB_UA);
    set_header(&mut out, "User-Agent", ua);
    if !api_origin.is_empty() {
        set_header(&mut out, "Origin", &api_origin);
    }
    let referer = item
        .page_url
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}/", api_origin.trim_end_matches('/')));
    set_header(&mut out, "Referer", &referer);
    if !out.keys().any(|k| k.eq_ignore_ascii_case("accept")) {
        set_header(&mut out, "Accept", "application/json, text/plain, */*");
    }
    if method.eq_ignore_ascii_case("POST") && !out.keys().any(|k| k.eq_ignore_ascii_case("content-type")) {
        set_header(&mut out, "Content-Type", "application/json");
    }
    set_header(&mut out, "Cookie", cookie);
    // Keep non-header bookkeeping fields out (login_url etc. are not headers).
    for meta in ["login_url", "capture_mode", "session_profile", "unit_label"] {
        if let Some(k) = out.keys().find(|k| k.eq_ignore_ascii_case(meta)).cloned() {
            out.remove(&k);
        }
    }
    let _ = existing;
    out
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

    let mut cfg: AppConfig = config::load();

    // ── DeepSeek platform web token ──────────────────────────────────────
    if provider_id == "deepseek_web" {
        let token = item
            .auth_token
            .clone()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| "尚未捕获 DeepSeek 登录态：请先在左侧窗口登录，并打开「用量」页面".to_string())?;
        // Verify the token before saving so the user gets immediate feedback.
        deepseek::verify_usage_token(&token)
            .await
            .map_err(|e| format!("登录态验证失败：{}。请重新登录 DeepSeek 平台并打开用量页面后再试。", e))?;
        let d = cfg.deepseek.get_or_insert_with(Default::default);
        d.enabled = true;
        d.usage_token = Some(token);
        config::save(&cfg)?;
        close_wizard(app, &provider_id);
        let _ = app.emit("wizard-finished", serde_json::json!({ "providerId": provider_id }));
        return Ok(serde_json::json!({
            "ok": true,
            "provider": "deepseek_web",
            "usageTokenSaved": true,
            "url": "https://platform.deepseek.com/usage"
        }));
    }

    // ── WorkBuddy / AutoClaw session capture ─────────────────────────────
    let remaining_path = remaining_path.trim().to_string();
    if remaining_path.is_empty() {
        return Err("请选择剩余积分字段".into());
    }
    let win = app
        .get_webview_window(&wizard_label(&provider_id))
        .ok_or_else(|| "登录窗口已关闭，请重新连接".to_string())?;

    let login_url = win
        .url()
        .ok()
        .map(|u| u.to_string())
        .unwrap_or_default();
    let login_origin = Url::parse(&login_url)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default();
    let api_origin = origin_of(&item.url, &login_origin);
    let mut origins = Vec::new();
    for o in [
        api_origin.clone(),
        login_origin.clone(),
        default_login_url(&provider_id).to_string(),
    ] {
        if !o.is_empty() && !origins.contains(&o) {
            origins.push(o);
        }
    }
    let cookie = collect_cookies(&win, &origins);
    if cookie.is_empty() {
        return Err("没有读取到登录态：请先在弹出的浏览器窗口里完成登录，再打开用量/套餐页面".into());
    }

    let method = item.method.clone();
    let mut probe: HttpProbeConfig = match provider_id.as_str() {
        "workbuddy" => cfg.workbuddy.clone().unwrap_or_else(|| HttpProbeConfig {
            name: Some("WorkBuddy".into()),
            unit_label: Some("积分".into()),
            ..Default::default()
        }),
        _ => cfg.autoclaw.clone().unwrap_or_else(|| HttpProbeConfig {
            name: Some("AutoClaw".into()),
            unit_label: Some("积分".into()),
            ..Default::default()
        }),
    };
    probe.enabled = true;
    probe.url = item.url.clone();
    probe.method = Some(method.clone());
    probe.body_template = item.request_body.clone();
    probe.remaining_path = Some(remaining_path);
    probe.total_path = total_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    probe.remaining_pct_path = remaining_pct_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let headers = build_session_headers(
        &item,
        &cookie,
        &item.url,
        &login_origin,
        &method,
        &probe.headers,
    );
    probe.headers = headers;
    probe.capture_mode = Some("session".into());
    probe.session_profile = Some(provider_id.clone());
    probe.session_updated_at = Some(now_ms());
    probe.note = Some("已通过应用内登录向导自动捕获（含浏览器请求头）".into());

    // Verify the captured request BEFORE saving; keeps stale/partial captures
    // from silently replacing a working config and tells the user what went wrong.
    let check = http_probe::fetch(&provider_id, &probe).await;
    if !check.ok {
        let msg = check.error.unwrap_or_else(|| "未知错误".into());
        return Err(format!(
            "登录态验证失败：{}。请确认已在左侧窗口登录并打开了用量/积分页面，等待捕获到数据后重试。",
            msg
        ));
    }

    match provider_id.as_str() {
        "workbuddy" => cfg.workbuddy = Some(probe.clone()),
        _ => cfg.autoclaw = Some(probe.clone()),
    }
    let remaining_val = check.items.first().and_then(|i| i.remaining);
    config::save(&cfg)?;
    close_wizard(app, &provider_id);
    let _ = app.emit("wizard-finished", serde_json::json!({ "providerId": provider_id }));
    Ok(serde_json::json!({
        "ok": true,
        "url": item.url,
        "remainingPath": probe.remaining_path,
        "remaining": remaining_val,
        "cookieCount": probe.headers.get("Cookie").map(|c| c.split(';').count()).unwrap_or(0),
        "verified": true
    }))
}