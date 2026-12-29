pub mod deepseek;
pub mod glm;
pub mod http_probe;

use crate::config::AppConfig;
use crate::history::{now_ms, rate_per_day, ProviderReport, QuotaItem};
use serde::{Deserialize, Serialize};

/// A provider with computed extras, as shown in the panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderOverview {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub source: String,
    pub configured: bool,
    pub ok: bool,
    pub error: Option<String>,
    pub items: Vec<QuotaItem>,
    pub balance: Option<f64>,
    pub granted_balance: Option<f64>,
    pub currency: Option<String>,
    /// consumption rate per day (pct-points/day for window, currency/day for balance)
    pub rate_per_day: Option<f64>,
    pub days_left: Option<f64>,
    /// headline remaining percentage 0-100 (for ranking)
    pub remaining_pct: Option<f64>,
    /// good | warn | danger | unknown
    pub level: String,
    /// true when a session-captured provider returned 401/403
    #[serde(default)]
    pub session_expired: bool,
    /// plan tier (GLM: lite / pro / max)
    #[serde(default)]
    pub plan: Option<String>,
    /// DeepSeek today's request count
    #[serde(default)]
    pub today_requests: Option<u64>,
    /// DeepSeek today's token total
    #[serde(default)]
    pub today_tokens: Option<u64>,
    /// non-fatal error while fetching today's usage
    #[serde(default)]
    pub usage_error: Option<String>,
    /// DeepSeek web login token missing or expired
    #[serde(default)]
    pub usage_unauthorized: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub providers: Vec<ProviderOverview>,
    pub suggestion: String,
    pub alert_threshold_pct: f64,
    pub updated_at: i64,
}

pub async fn poll_all(cfg: &AppConfig) -> Vec<ProviderReport> {
    let mut reports = Vec::new();

    if let Some(g) = cfg.glm.as_ref().filter(|g| g.enabled && !g.api_key.is_empty()) {
        reports.push(glm::fetch(g).await);
    }
    if let Some(d) = cfg.deepseek.as_ref().filter(|d| {
        let has_token = d
            .usage_token
            .as_deref()
            .map(|t| !t.trim().is_empty())
            .unwrap_or(false);
        d.enabled && (!d.api_key.is_empty() || has_token)
    }) {
        reports.push(deepseek::fetch(d).await);
    }
    if let Some(w) = cfg.workbuddy.as_ref().filter(|w| w.enabled && !w.url.is_empty()) {
        let mut r = http_probe::fetch("workbuddy", w).await;
        r.name = "WorkBuddy".into();
        r.source = if w.capture_mode.as_deref() == Some("session") {
            "session".into()
        } else {
            "unofficial".into()
        };
        reports.push(r);
    }
    if let Some(a) = cfg.autoclaw.as_ref().filter(|a| a.enabled && !a.url.is_empty()) {
        let mut r = http_probe::fetch("autoclaw", a).await;
        r.name = "AutoClaw".into();
        r.source = if a.capture_mode.as_deref() == Some("session") {
            "session".into()
        } else {
            "unofficial".into()
        };
        reports.push(r);
    }

    // AutoClaw manual fallback / additional manual entry
    if let Some(m) = cfg.autoclaw_manual.as_ref().filter(|m| m.enabled) {
        let has_auto = reports
            .iter()
            .any(|r| r.id == "autoclaw" && r.ok && r.headline.is_some());
        if !has_auto {
            reports.push(ProviderReport {
                id: "autoclaw_manual".into(),
                name: "AutoClaw".into(),
                kind: "credits".into(),
                source: "manual".into(),
                ok: m.remaining.is_some(),
                error: if m.remaining.is_some() {
                    None
                } else {
                    Some("尚未手动录入".into())
                },
                items: match (m.remaining, m.total) {
                    (Some(rem), Some(tot)) => {
                        let rp = if tot > 0.0 {
                            Some((rem / tot * 100.0).clamp(0.0, 100.0))
                        } else {
                            None
                        };
                        vec![QuotaItem {
                            label: "手动录入".into(),
                            sub: Some("当前周期".into()),
                            remaining_pct: rp,
                            used_pct: rp.map(|p| (100.0 - p).clamp(0.0, 100.0)),
                            remaining: Some(rem),
                            total: Some(tot),
                            reset_at: None,
                        }]
                    }
                    (Some(rem), None) => vec![QuotaItem {
                        label: "手动录入".into(),
                        sub: Some("当前周期".into()),
                        remaining_pct: None,
                        used_pct: None,
                        remaining: Some(rem),
                        total: None,
                        reset_at: None,
                    }],
                    _ => vec![],
                },
                balance: None,
                granted_balance: None,
                currency: None,
                headline: m.remaining,
                plan: None,
                today_requests: None,
                today_tokens: None,
                usage_error: None,
                usage_unauthorized: false,
                updated_at: m.updated_at.unwrap_or_else(now_ms),
            });
        }
    }

    reports
}

pub fn build_overview(reports: &[ProviderReport], cfg: &AppConfig) -> Overview {
    let threshold = cfg.alert_threshold_pct();
    let mut providers: Vec<ProviderOverview> = Vec::new();

    for r in reports {
        let (remaining_pct, rate, days_left) = match r.kind.as_str() {
            "balance" => {
                let rate = rate_per_day(&r.id, 30.0);
                let days = match (r.balance, rate) {
                    (Some(b), Some(rt)) if rt > 0.0001 => Some((b / rt).min(9999.0)),
                    _ => None,
                };
                // map days-left to a pseudo percentage for ranking (14 days = 100%)
                let pct = days.map(|d| (d / 14.0 * 100.0).clamp(0.0, 100.0));
                (pct, rate, days)
            }
            "window" | "credits" | "manual" => {
                let pct = r
                    .items
                    .iter()
                    .filter_map(|i| i.remaining_pct)
                    .fold(None::<f64>, |acc, v| match acc {
                        Some(a) => Some(a.min(v)),
                        None => Some(v),
                    })
                    .or(r.headline.filter(|h| (0.0..=100.0).contains(h)));
                let rate = rate_per_day(&r.id, 7.0);
                let days = None;
                (pct, rate, days)
            }
            _ => (None, None, None),
        };

        let level = match remaining_pct {
            Some(p) if p < threshold => "danger".into(),
            Some(p) if p < 50.0 => "warn".into(),
            Some(_) => "good".into(),
            None if r.ok => "unknown".into(),
            None => "unknown".into(),
        };

        providers.push(ProviderOverview {
            id: r.id.clone(),
            name: r.name.clone(),
            kind: r.kind.clone(),
            source: r.source.clone(),
            configured: r.ok || r.error.is_none(),
            ok: r.ok,
            error: r.error.clone(),
            items: r.items.clone(),
            balance: r.balance,
            granted_balance: r.granted_balance,
            currency: r.currency.clone(),
            rate_per_day: rate,
            days_left,
            remaining_pct,
            level,
            session_expired: r
                .error
                .as_deref()
                .map(|e| e.contains("会话已过期"))
                .unwrap_or(false),
            plan: r.plan.clone(),
            today_requests: r.today_requests,
            today_tokens: r.today_tokens,
            usage_error: r.usage_error.clone(),
            usage_unauthorized: r.usage_unauthorized,
            updated_at: r.updated_at,
        });
    }

    providers.sort_by(|a, b| b.remaining_pct.partial_cmp(&a.remaining_pct).unwrap_or(std::cmp::Ordering::Equal));

    let suggestion = build_suggestion(&providers, threshold);
    Overview {
        providers,
        suggestion,
        alert_threshold_pct: threshold,
        updated_at: now_ms(),
    }
}

fn build_suggestion(providers: &[ProviderOverview], threshold: f64) -> String {
    let usable: Vec<&ProviderOverview> = providers
        .iter()
        .filter(|p| p.ok && p.remaining_pct.is_some())
        .collect();
    // Credits-only tools (e.g. WorkBuddy) may have a remaining balance without a
    // configured total, so no percentage is available: still worth recommending.
    let credit_only: Vec<&ProviderOverview> = providers
        .iter()
        .filter(|p| {
            p.ok
                && p.remaining_pct.is_none()
                && p.kind == "credits"
                && p.items.iter().any(|i| i.remaining.unwrap_or(0.0) > 0.0)
        })
        .collect();
    if usable.is_empty() && credit_only.is_empty() {
        return "还没有可用的比例额度数据：请打开面板完成各工具的配置。".into();
    }
    // Prefer tools that are still above the alert line; recommending a 0%-left
    // tool would be nonsense.
    let healthy: Vec<&ProviderOverview> = usable
        .iter()
        .filter(|p| p.remaining_pct.unwrap_or(0.0) > threshold)
        .copied()
        .collect();
    let danger: Vec<&ProviderOverview> = usable
        .iter()
        .filter(|p| p.level == "danger")
        .copied()
        .collect();
    let danger_suffix = if danger.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = danger.iter().map(|p| p.name.clone()).collect();
        format!("；{} 已低于告警线，省着点用", names.join("、"))
    };
    if let Some(best) = healthy.first() {
        let bp = best.remaining_pct.unwrap_or_default();
        let mut s = format!("建议优先使用 {}（剩余 {:.0}%）", best.name, bp);
        s.push_str(&danger_suffix);
        if best.level == "danger" {
            s.push_str("；所有工具都偏紧，考虑先处理低优先级任务或补充额度");
        }
        s.push('.');
        return s;
    }
    if let Some(best) = credit_only.first() {
        let rem = best
            .items
            .iter()
            .filter_map(|i| i.remaining)
            .fold(0.0_f64, f64::max);
        let mut s = format!("建议优先使用 {}（剩余 {} 积分）", best.name, fmt_num(rem));
        s.push_str(&danger_suffix);
        s.push('.');
        return s;
    }
    format!(
        "所有套餐额度都低于告警线（剩余 < {:.0}%）：建议先补充额度，或只处理低优先级任务。",
        threshold
    )
}

fn fmt_num(v: f64) -> String {
    if (v.fract()).abs() < 1e-9 {
        format!("{:.0}", v)
    } else {
        let s = format!("{:.2}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}
