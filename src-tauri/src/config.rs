use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GlmConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub api_key: String,
    /// https://open.bigmodel.cn (default) or https://api.z.ai
    #[serde(default)]
    pub base: Option<String>,
    /// "raw" (bigmodel.cn) or "bearer" (z.ai); default derived from base
    #[serde(default)]
    pub auth: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeepseekConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base: Option<String>,
    /// Web login token of platform.deepseek.com (captured from the
    /// `Authorization: Bearer ...` header of the usage page API).
    /// Required for today's request count / token usage.
    #[serde(default)]
    pub usage_token: Option<String>,
}

/// Generic HTTP probe for providers without official APIs
/// (WorkBuddy unofficial endpoint, AutoClaw reverse-engineered endpoint).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HttpProbeConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
    /// "GET" (default) or "POST"
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// JSON paths like "data.limits[0].remaining"; empty = not configured yet
    #[serde(default)]
    pub total_path: Option<String>,
    #[serde(default)]
    pub used_path: Option<String>,
    #[serde(default)]
    pub remaining_path: Option<String>,
    /// path to a 0-100 remaining percentage
    #[serde(default)]
    pub remaining_pct_path: Option<String>,
    /// path to epoch-ms reset time
    #[serde(default)]
    pub reset_path: Option<String>,
    #[serde(default)]
    pub unit_label: Option<String>,
    /// comment shown in the panel
    #[serde(default)]
    pub note: Option<String>,
    /// "session" (connected via in-app login wizard) | "legacy_cookie" (manual)
    #[serde(default)]
    pub capture_mode: Option<String>,
    /// persistent WebView profile name; defaults to the provider id
    #[serde(default)]
    pub session_profile: Option<String>,
    /// login entry page opened by the wizard
    #[serde(default)]
    pub login_url: Option<String>,
    /// epoch-ms when the session cookie was captured
    #[serde(default)]
    pub session_updated_at: Option<i64>,
    /// exact request body captured during login, replayed on polling
    #[serde(default)]
    pub body_template: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ManualConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub remaining: Option<f64>,
    #[serde(default)]
    pub total: Option<f64>,
    #[serde(default)]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    /// poll interval in minutes, default 10
    #[serde(default)]
    pub poll_minutes: Option<u64>,
    /// alert when remaining pct below this, default 20
    #[serde(default)]
    pub alert_threshold_pct: Option<f64>,
    #[serde(default)]
    pub glm: Option<GlmConfig>,
    #[serde(default)]
    pub deepseek: Option<DeepseekConfig>,
    #[serde(default)]
    pub workbuddy: Option<HttpProbeConfig>,
    #[serde(default)]
    pub autoclaw: Option<HttpProbeConfig>,
    #[serde(default)]
    pub autoclaw_manual: Option<ManualConfig>,
}

impl AppConfig {
    pub fn poll_minutes(&self) -> u64 {
        self.poll_minutes.unwrap_or(10).max(1)
    }
    pub fn alert_threshold_pct(&self) -> f64 {
        self.alert_threshold_pct.unwrap_or(20.0)
    }
}

pub fn config_dir() -> PathBuf {
    let base = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ai-usage-dock");
    let _ = fs::create_dir_all(&base);
    base
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn load() -> AppConfig {
    let path = config_path();
    if !path.exists() {
        return AppConfig::default();
    }
    match fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

pub fn save(cfg: &AppConfig) -> Result<(), String> {
    let path = config_path();
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from(0o600));
    }
    fs::write(&path, json).map_err(|e| e.to_string())
}

pub fn debug_log(msg: &str) {
    let log = std::env::temp_dir().join("aidock-debug.log");
    let line = format!("[{}] {}\n", std::process::id(), msg);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Ensure a config file with helpful placeholders exists.
pub fn ensure_created() {
    debug_log("ensure_created entered");
    let path = config_path();
    debug_log(&format!("config_path = {}", path.display()));
    if path.exists() {
        debug_log("config exists, skip");
        return;
    }
    let example = AppConfig {
        poll_minutes: Some(10),
        alert_threshold_pct: Some(20.0),
        glm: Some(GlmConfig {
            enabled: false,
            api_key: String::new(),
            base: None,
            auth: None,
        }),
        deepseek: Some(DeepseekConfig {
            enabled: false,
            api_key: String::new(),
            base: None,
            usage_token: None,
        }),
        workbuddy: Some(HttpProbeConfig {
            enabled: false,
            name: Some("WorkBuddy".into()),
            method: Some("POST".into()),
            url: "https://www.workbuddy.cn/billing/meter/get-user-resource-summary".into(),
            headers: HashMap::new(),
            unit_label: Some("积分".into()),
            note: Some("推荐点击卡片上的「连接账号」弹窗登录自动捕获；也可在高级配置里手动填 Cookie".into()),
            login_url: Some("https://www.workbuddy.cn/".into()),
            ..Default::default()
        }),
        autoclaw: Some(HttpProbeConfig {
            enabled: false,
            name: Some("AutoClaw".into()),
            method: Some("POST".into()),
            url: String::new(),
            headers: HashMap::new(),
            unit_label: Some("积分".into()),
            note: Some("推荐点击卡片上的「连接账号」用 Z.AI 统一账号登录自动捕获；或手动录入积分".into()),
            login_url: Some("https://autoclaw.zhipuai.cn/".into()),
            ..Default::default()
        }),
        autoclaw_manual: Some(ManualConfig {
            enabled: true,
            ..Default::default()
        }),
    };
    match save(&example) {
        Ok(_) => debug_log("example config saved"),
        Err(e) => debug_log(&format!("save failed: {}", e)),
    }
}
