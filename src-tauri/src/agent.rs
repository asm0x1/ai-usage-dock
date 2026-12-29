//! ZCode agent status monitor.
//!
//! ZCode fires process hooks on six events (UserPromptSubmit / PreToolUse /
//! PostToolUse / PostToolUseFailure / PermissionRequest / Stop). Our hook
//! script (`aidock-zcode-hook.py`) reduces each event to a small UDP datagram
//! and sends it to 127.0.0.1:18788, where this app listens. The state machine
//! mirrors the well-known ZCode status-bridge design:
//!
//!   UserPromptSubmit                     -> thinking
//!   PreToolUse                           -> tool     (tool name + detail)
//!   PermissionRequest                    -> waiting  (tool name + detail)
//!   PostToolUse / PostToolUseFailure     -> thinking
//!   Stop                                 -> done
//!
//! Selection rules (in order):
//!   1. A session waiting for approval wins outright and never decays.
//!   2. Otherwise a busy session that is still "talking" (event within
//!      BUSY_GRACE) wins by priority: tool > thinking.
//!   3. Otherwise the most recent event wins, so a fresh "done" is shown
//!      while a stale sub-agent tool state decays.
//! A busy session with no events for IDLE_AFTER falls back to idle.

use crate::config;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const AGENT_UDP_PORT: u16 = 18788;
const STALE_AFTER_MS: i64 = 120_000;
const BUSY_GRACE_MS: i64 = 20_000;
const IDLE_AFTER_MS: i64 = 900_000;
const HOOK_MARKER: &str = "aidock-zcode-hook.py";
const HOOK_SCRIPT: &str = include_str!("../hooks/aidock-zcode-hook.py");
const HOOK_EVENTS: [&str; 6] = [
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Stop",
];

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentStatus {
    /// thinking | tool | waiting | done | idle
    pub state: String,
    /// tool currently running (only for tool / waiting)
    pub tool: String,
    /// what the tool is doing: Bash command / Edit file name ...
    pub detail: String,
    /// project (folder name) of the active session
    pub project: String,
    /// seconds since the last event of the selected session
    pub age: f64,
    /// seconds spent in the current state
    pub dur: f64,
    /// number of fresh sessions
    pub active: u32,
    /// busy state older than STALE_AFTER (probably abandoned)
    pub stale: bool,
    pub seq: u64,
    /// epoch ms of the last event (0 = never heard from ZCode)
    pub ts: i64,
    /// whether our ZCode hook is present in ~/.zcode/cli/config.json
    pub hook_installed: bool,
    /// python interpreter configured for the hook
    pub python: Option<String>,
    /// path of the hook script on disk
    pub hook_script: String,
    pub udp_port: u16,
    /// true if any session is known (fresh or not)
    pub has_sessions: bool,
}

#[derive(Debug, Clone)]
struct SessionInfo {
    state: String,
    tool: String,
    detail: String,
    project: String,
    since_ms: i64,
    last_ms: i64,
}

#[derive(Default)]
struct Monitor {
    sessions: Mutex<HashMap<String, SessionInfo>>,
    seq: AtomicU64,
    last_event_ms: Mutex<i64>,
}

fn monitor() -> &'static Monitor {
    static M: OnceLock<Monitor> = OnceLock::new();
    M.get_or_init(Monitor::default)
}

#[derive(Debug, Deserialize)]
#[allow(non_snake_case)]
struct HookEvent {
    #[serde(alias = "hookEventName", alias = "event")]
    hook_event_name: Option<String>,
    #[serde(alias = "sessionId")]
    session_id: Option<String>,
    #[serde(alias = "toolName")]
    tool_name: Option<String>,
    detail: Option<String>,
    cwd: Option<String>,
    tool_input: Option<serde_json::Value>,
    #[serde(alias = "toolInput")]
    toolInput: Option<serde_json::Value>,
}

fn event_state(event: &str) -> Option<&'static str> {
    match event {
        "UserPromptSubmit" => Some("thinking"),
        "PreToolUse" => Some("tool"),
        "PermissionRequest" => Some("waiting"),
        "PostToolUse" | "PostToolUseFailure" => Some("thinking"),
        "Stop" => Some("done"),
        "SessionStart" | "SessionEnd" => Some("idle"),
        _ => None,
    }
}

fn clip(s: &str, max: usize) -> String {
    let cleaned: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= max {
        cleaned
    } else {
        let mut out: String = cleaned.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn basename(p: &str) -> String {
    let t = p.trim_end_matches(['/', '\\']);
    t.rsplit(['/', '\\']).next().unwrap_or("").to_string()
}

/// Fallback detail extraction when the hook script only forwarded `tool_input`.
fn describe_tool(tool: &str, ti: &serde_json::Value) -> String {
    let s = |key: &str| -> String {
        ti.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let raw = match tool {
        "Bash" => s("command"),
        "Edit" | "Write" | "Read" | "MultiEdit" | "NotebookEdit" => {
            let p = s("file_path");
            let p = if p.is_empty() { s("path") } else { p };
            let p = if p.is_empty() { s("notebook_path") } else { p };
            basename(&p)
        }
        "Grep" | "Glob" => {
            let p = s("pattern");
            if p.is_empty() { s("path") } else { p }
        }
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        "Agent" | "Task" => {
            let d = s("description");
            if d.is_empty() { s("subagent_type") } else { d }
        }
        _ => {
            for key in [
                "command", "file_path", "path", "pattern", "url", "query", "description", "prompt",
            ] {
                let v = s(key);
                if !v.is_empty() {
                    if key == "file_path" || key == "path" {
                        return clip(&basename(&v), 60);
                    }
                    return clip(&v, 60);
                }
            }
            String::new()
        }
    };
    clip(&raw, 60)
}

/// Ingest one UDP datagram (already parsed to str). Returns true if a session changed.
pub fn ingest(payload: &str) -> bool {
    let Ok(ev) = serde_json::from_str::<HookEvent>(payload) else {
        return false;
    };
    let Some(event) = ev.hook_event_name.as_deref() else {
        return false;
    };
    let Some(state) = event_state(event) else {
        return false;
    };
    let sid = ev
        .session_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "unknown".into());
    let is_tool_state = state == "tool" || state == "waiting";
    let tool = if is_tool_state {
        ev.tool_name.unwrap_or_default()
    } else {
        String::new()
    };
    let mut detail = ev.detail.unwrap_or_default().trim().to_string();
    if is_tool_state && detail.is_empty() {
        let ti = ev.tool_input.or(ev.toolInput);
        if let Some(ti) = ti {
            detail = describe_tool(&tool, &ti);
        }
    }
    detail = clip(&detail, 60);
    let cwd = ev.cwd.unwrap_or_default().replace('\\', "/");
    let cwd = cwd.trim_end_matches('/');
    let project = cwd.rsplit('/').next().unwrap_or("").to_string();

    let now = now_ms();
    let m = monitor();
    {
        let mut sessions = m.sessions.lock().unwrap();
        let prev = sessions.get(&sid).cloned();
        let same_state = prev
            .as_ref()
            .map(|p| p.state == state && p.tool == tool)
            .unwrap_or(false);
        let since_ms = if same_state {
            prev.as_ref().map(|p| p.since_ms).unwrap_or(now)
        } else {
            now
        };
        let project = if project.is_empty() {
            prev.as_ref().map(|p| p.project.clone()).unwrap_or_default()
        } else {
            project
        };
        sessions.insert(
            sid,
            SessionInfo {
                state: state.to_string(),
                tool,
                detail,
                project,
                since_ms,
                last_ms: now,
            },
        );
        // Prune sessions that have been silent longer than IDLE_AFTER.
        sessions.retain(|_, v| now - v.last_ms <= IDLE_AFTER_MS);
    }
    *m.last_event_ms.lock().unwrap() = now;
    m.seq.fetch_add(1, Ordering::Relaxed);
    true
}

fn prio(state: &str) -> u8 {
    match state {
        "tool" => 2,
        "thinking" => 1,
        _ => 0,
    }
}

fn compute_status() -> AgentStatus {
    let m = monitor();
    let now = now_ms();
    let sessions: Vec<SessionInfo> = m.sessions.lock().unwrap().values().cloned().collect();
    let last_event_ms = *m.last_event_ms.lock().unwrap();

    let waiting: Vec<&SessionInfo> = sessions.iter().filter(|s| s.state == "waiting").collect();
    let fresh: Vec<&SessionInfo> = sessions
        .iter()
        .filter(|s| now - s.last_ms <= STALE_AFTER_MS)
        .collect();

    let best: Option<&SessionInfo> = if !waiting.is_empty() {
        waiting.into_iter().max_by_key(|s| s.last_ms)
    } else {
        let talking: Vec<&SessionInfo> = fresh
            .iter()
            .filter(|s| {
                (s.state == "thinking" || s.state == "tool") && now - s.last_ms <= BUSY_GRACE_MS
            })
            .copied()
            .collect();
        if !talking.is_empty() {
            talking
                .into_iter()
                .max_by_key(|s| (prio(&s.state), s.last_ms))
        } else if !fresh.is_empty() {
            fresh.iter().copied().max_by_key(|s| s.last_ms)
        } else {
            // No fresh session: keep showing the last one briefly so "思考完成"
            // stays visible until IDLE_AFTER.
            sessions.iter().max_by_key(|s| s.last_ms)
        }
    };

    let hook_info = hook_state();
    let (mut state, mut tool, mut detail, project, age, dur, last_ms) = match best {
        Some(s) => {
            let age = ((now - s.last_ms).max(0) as f64) / 1000.0;
            let dur = ((now - s.since_ms).max(0) as f64) / 1000.0;
            (
                s.state.clone(),
                s.tool.clone(),
                s.detail.clone(),
                s.project.clone(),
                age,
                dur,
                s.last_ms,
            )
        }
        None => ("idle".to_string(), String::new(), String::new(), String::new(), 0.0, 0.0, 0),
    };
    let age_ms = (now - last_ms).max(0);
    if (state == "thinking" || state == "tool") && best.is_some() && age_ms > IDLE_AFTER_MS {
        state = "idle".into();
        tool.clear();
        detail.clear();
    }
    let stale = (state == "thinking" || state == "tool") && age_ms > STALE_AFTER_MS && best.is_some();
    let active = if waiting_present(&sessions) {
        0
    } else {
        fresh.len() as u32
    };

    AgentStatus {
        state,
        tool,
        detail,
        project,
        age,
        dur,
        active,
        stale,
        seq: m.seq.load(Ordering::Relaxed),
        ts: last_event_ms,
        hook_installed: hook_info.installed,
        python: hook_info.python,
        hook_script: hook_info.script,
        udp_port: AGENT_UDP_PORT,
        has_sessions: !sessions.is_empty(),
    }
}

fn waiting_present(sessions: &[SessionInfo]) -> bool {
    sessions.iter().any(|s| s.state == "waiting")
}

pub fn status() -> AgentStatus {
    compute_status()
}

// ───────────────────────────── hook installation ─────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct HookInfo {
    pub installed: bool,
    pub python: Option<String>,
    pub script: String,
    pub config_path: String,
    pub udp_port: u16,
    pub events: Vec<String>,
}

fn zcode_config_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".zcode")
        .join("cli")
        .join("config.json")
}

pub fn hook_script_path() -> PathBuf {
    config::config_dir().join("hooks").join(HOOK_MARKER)
}

fn entry_is_ours(entry: &serde_json::Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|hooks| {
            hooks.iter().any(|h| {
                let cmd = h.get("command").and_then(|c| c.as_str()).unwrap_or("");
                let args = h
                    .get("args")
                    .and_then(|a| a.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| a.as_str())
                            .any(|a| a.contains(HOOK_MARKER))
                    })
                    .unwrap_or(false);
                cmd.contains(HOOK_MARKER) || args
            })
        })
        .unwrap_or(false)
}

fn find_python() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let check_py3 = |p: &str| -> bool {
            let mut v = Command::new(p);
            v.args(["-c", "import sys;sys.exit(0 if sys.version_info[0]==3 else 1)"]);
            v.creation_flags(CREATE_NO_WINDOW);
            v.status().map(|s| s.success()).unwrap_or(false)
        };
        // 1) Stable install locations first — never pick an interpreter that
        //    lives inside some other app's sandbox/temp runtime.
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(local) = dirs::data_local_dir() {
            if let Ok(rd) = std::fs::read_dir(local.join("Programs").join("Python")) {
                for e in rd.flatten() {
                    let p = e.path().join("python.exe");
                    if p.exists() {
                        candidates.push(p);
                    }
                }
            }
        }
        for letter in ["C", "D", "E"] {
            let root = PathBuf::from(format!("{}:\\", letter));
            if let Ok(rd) = std::fs::read_dir(&root) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_lowercase();
                    if name.starts_with("python") {
                        let p = e.path().join("python.exe");
                        if p.exists() {
                            candidates.push(p);
                        }
                    }
                }
            }
        }
        candidates.sort();
        candidates.reverse();
        for p in &candidates {
            if let Some(s) = p.to_str() {
                if check_py3(s) {
                    return Some(s.to_string());
                }
            }
        }
        // 2) py launcher (resolves the registered system install).
        let out = Command::new("py")
            .args(["-3", "-c", "import sys;print(sys.executable)"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok();
        if let Some(out) = out {
            if out.status.success() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !p.is_empty() && check_py3(&p) {
                    return Some(p);
                }
            }
        }
        // 3) `python` on PATH, skipping interpreters inside sandbox/temp dirs.
        if let Ok(out) = Command::new("python")
            .args(["-c", "import sys;print(sys.executable)"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let lower = p.to_lowercase();
                let ephemeral = lower.contains("sandbox_runtime")
                    || lower.contains("\\temp\\")
                    || lower.contains("\\tmp\\")
                    || lower.contains("windowsapps");
                if !p.is_empty() && !ephemeral && check_py3(&p) {
                    return Some(p);
                }
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        for prog in ["python3", "/usr/bin/python3", "/opt/homebrew/bin/python3", "python"] {
            if let Ok(out) = Command::new(prog)
                .args(["-c", "import sys;print(sys.executable)"])
                .output()
            {
                if out.status.success() {
                    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !p.is_empty() {
                        return Some(p);
                    }
                }
            }
        }
        None
    }
}

fn read_zcode_config() -> Result<serde_json::Value, String> {
    let path = zcode_config_path();
    if !path.exists() {
        return Ok(serde_json::json!({}));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败: {}", path.display(), e))?;
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str::<serde_json::Value>(&text)
        .map_err(|e| format!("{} 不是有效的 JSON: {}", path.display(), e))
}

fn configured_python(v: &serde_json::Value) -> Option<String> {
    let events = v.get("hooks")?.get("events")?.as_object()?;
    for arr in events.values() {
        for entry in arr.as_array()? {
            if !entry_is_ours(entry) {
                continue;
            }
            for h in entry.get("hooks").and_then(|h| h.as_array())? {
                if let Some(cmd) = h.get("command").and_then(|c| c.as_str()) {
                    if !cmd.is_empty() {
                        return Some(cmd.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn hook_state() -> HookInfo {
    let path = zcode_config_path();
    let script = hook_script_path();
    let mut installed = false;
    let mut python = None;
    if let Ok(v) = read_zcode_config() {
        if let Some(events) = v
            .get("hooks")
            .and_then(|h| h.get("events"))
            .and_then(|e| e.as_object())
        {
            installed = events
                .values()
                .any(|arr| arr.as_array().map(|a| a.iter().any(entry_is_ours)).unwrap_or(false));
            if installed {
                python = configured_python(&v);
            }
        }
    }
    HookInfo {
        installed,
        python,
        script: script.to_string_lossy().into_owned(),
        config_path: path.to_string_lossy().into_owned(),
        udp_port: AGENT_UDP_PORT,
        events: HOOK_EVENTS.iter().map(|s| s.to_string()).collect(),
    }
}

pub fn install_hook() -> Result<HookInfo, String> {
    let python = find_python()
        .ok_or_else(|| "未找到 Python 3：请先安装 Python 3（安装时勾选 Add to PATH）后重试".to_string())?;
    let script_path = hook_script_path();
    if let Some(parent) = script_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {}", e))?;
    }
    std::fs::write(&script_path, HOOK_SCRIPT).map_err(|e| format!("写入钩子脚本失败: {}", e))?;

    let cfg_path = zcode_config_path();
    let mut cfg = read_zcode_config()?;
    if !cfg.is_object() {
        return Err(format!("{}: 顶层不是 JSON 对象", cfg_path.display()));
    }
    if cfg_path.exists() {
        let ts = chrono_like_stamp();
        let backup = cfg_path.with_extension(format!("json.bak-{}", ts));
        let _ = std::fs::copy(&cfg_path, &backup);
    } else if let Some(parent) = cfg_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 ZCode 配置目录失败: {}", e))?;
    }

    let obj = cfg.as_object_mut().unwrap();
    let hooks = obj
        .entry("hooks".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !hooks.is_object() {
        *hooks = serde_json::json!({});
    }
    hooks["enabled"] = serde_json::Value::Bool(true);
    let events = hooks
        .as_object_mut()
        .unwrap()
        .entry("events".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !events.is_object() {
        *events = serde_json::json!({});
    }
    let events_obj = events.as_object_mut().unwrap();
    let entry = serde_json::json!({
        "hooks": [{
            "type": "process",
            "command": python,
            "args": [script_path.to_string_lossy()],
            "timeoutMs": 5000
        }]
    });
    for ev in HOOK_EVENTS {
        let arr = events_obj
            .entry(ev.to_string())
            .or_insert_with(|| serde_json::json!([]));
        if !arr.is_array() {
            *arr = serde_json::json!([]);
        }
        let list = arr.as_array_mut().unwrap();
        list.retain(|e| !entry_is_ours(e));
        list.push(entry.clone());
    }

    let text = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&cfg_path, text).map_err(|e| format!("写入 ZCode 配置失败: {}", e))?;
    Ok(hook_state())
}

pub fn uninstall_hook() -> Result<HookInfo, String> {
    let cfg_path = zcode_config_path();
    if !cfg_path.exists() {
        return Ok(hook_state());
    }
    let mut cfg = read_zcode_config()?;
    if let Some(events) = cfg
        .get_mut("hooks")
        .and_then(|h| h.get_mut("events"))
        .and_then(|e| e.as_object_mut())
    {
        let keys: Vec<String> = events.keys().cloned().collect();
        for k in keys {
            if let Some(arr) = events.get_mut(&k).and_then(|a| a.as_array_mut()) {
                arr.retain(|e| !entry_is_ours(e));
            }
            let empty = events
                .get(&k)
                .and_then(|a| a.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(false);
            if empty {
                events.remove(&k);
            }
        }
        if events.is_empty() {
            if let Some(h) = cfg.get_mut("hooks").and_then(|h| h.as_object_mut()) {
                h.remove("events");
            }
        }
    }
    let text = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&cfg_path, text).map_err(|e| format!("写入 ZCode 配置失败: {}", e))?;
    Ok(hook_state())
}

fn chrono_like_stamp() -> String {
    // yyyyMMdd-HHmmss from unix seconds (UTC is fine for a backup name).
    let secs = now_ms() / 1000;
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let (h, m, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // civil_from_days (Howard Hinnant)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, mo, d, h, m, s)
}