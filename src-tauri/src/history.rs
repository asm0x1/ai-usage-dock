use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Normalized quota item for a single billing window
/// (e.g. ZCode 5-hour rolling window, weekly window, monthly tool quota, or a credits pool).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuotaItem {
    /// short window name, e.g. "滚动剩余" / "每周剩余" / "每月剩余"
    pub label: String,
    /// secondary caption, e.g. "5 小时窗口"
    #[serde(default)]
    pub sub: Option<String>,
    /// remaining percentage 0-100
    pub remaining_pct: Option<f64>,
    /// used percentage 0-100 (100 = exhausted)
    #[serde(default)]
    pub used_pct: Option<f64>,
    /// remaining absolute value
    pub remaining: Option<f64>,
    /// total window size
    pub total: Option<f64>,
    /// epoch ms
    pub reset_at: Option<i64>,
}

/// Raw report of one provider, before rate computation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderReport {
    pub id: String,
    pub name: String,
    /// window | balance | credits | manual
    pub kind: String,
    /// official | unofficial | manual
    pub source: String,
    pub ok: bool,
    pub error: Option<String>,
    pub items: Vec<QuotaItem>,
    /// balance-style providers (DeepSeek)
    pub balance: Option<f64>,
    pub granted_balance: Option<f64>,
    pub currency: Option<String>,
    /// headline metric used for history/rate (remaining pct or balance)
    pub headline: Option<f64>,
    /// plan tier (GLM: data.level, e.g. "lite")
    #[serde(default)]
    pub plan: Option<String>,
    /// DeepSeek today's request count (platform web usage API)
    #[serde(default)]
    pub today_requests: Option<u64>,
    /// DeepSeek today's token total (prompt cache hit/miss + response)
    #[serde(default)]
    pub today_tokens: Option<u64>,
    /// non-fatal error while fetching today's usage (e.g. web login expired)
    #[serde(default)]
    pub usage_error: Option<String>,
    /// true when the platform web token is missing or expired
    #[serde(default)]
    pub usage_unauthorized: bool,
    pub updated_at: i64,
}

/// One point of history: provider headline value at time t.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub t: i64,
    pub p: String,
    pub v: f64,
}

pub fn cache_dir() -> PathBuf {
    let base = dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ai-usage-dock");
    let _ = fs::create_dir_all(&base);
    base
}

pub fn history_path() -> PathBuf {
    cache_dir().join("history.json")
}

pub fn load_history() -> Vec<Snapshot> {
    match fs::read_to_string(history_path()) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

pub fn append_history(reports: &[ProviderReport]) {
    let mut hist = load_history();
    let now = now_ms();
    for r in reports {
        if let Some(v) = r.headline {
            hist.push(Snapshot {
                t: now,
                p: r.id.clone(),
                v,
            });
        }
    }
    // prune: keep only snapshots from last 60 days
    let cutoff = now - 60 * 24 * 3600 * 1000;
    hist.retain(|s| s.t >= cutoff);
    // hard cap 20000 entries
    if hist.len() > 20000 {
        let drain = hist.len() - 20000;
        hist.drain(0..drain);
    }
    let _ = fs::write(history_path(), serde_json::to_string(&hist).unwrap_or_default());
}

/// Compute consumption rate per day for a provider over the given lookback days,
/// based on history snapshots. Returns (rate_per_day, lookback_days).
pub fn rate_per_day(provider: &str, lookback_days: f64) -> Option<f64> {
    let hist = load_history();
    let now = now_ms();
    let window_ms = (lookback_days * 24.0 * 3600.0 * 1000.0) as i64;
    let cutoff = now - window_ms;
    let pts: Vec<&Snapshot> = hist
        .iter()
        .filter(|s| s.p == provider && s.t >= cutoff)
        .collect();
    if pts.len() < 2 {
        return None;
    }
    let first = pts[0];
    let last = pts[pts.len() - 1];
    let span_days = (last.t - first.t) as f64 / 86_400_000.0;
    if span_days < 0.5 {
        return None;
    }
    // value decreases as it is consumed
    let consumed = first.v - last.v;
    Some(consumed / span_days)
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
