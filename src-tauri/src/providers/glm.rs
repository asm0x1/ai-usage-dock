use super::super::history::{now_ms, ProviderReport, QuotaItem};
use crate::config::GlmConfig;

/// GLM Coding Plan / ZCode quota endpoint.
/// GET {base}/api/monitor/usage/quota/limit
///
/// Returns quota per window (`remaining` absolute value + `percentage` used):
///   * unit 3  -> rolling 5-hour window  (滚动剩余)
///   * unit 6  -> weekly window          (每周剩余)
///   * TIME_LIMIT -> monthly tool calls  (每月剩余)
pub async fn fetch(cfg: &GlmConfig) -> ProviderReport {
    let base = cfg
        .base
        .clone()
        .unwrap_or_else(|| "https://open.bigmodel.cn".into());
    let auth = cfg.auth.clone().unwrap_or_else(|| {
        if base.contains("z.ai") {
            "bearer".into()
        } else {
            "raw".into()
        }
    });
    let url = format!("{}/api/monitor/usage/quota/limit", base.trim_end_matches('/'));

    let client = reqwest::Client::new();
    let mut req = client
        .get(&url)
        .header("Accept", "application/json")
        .timeout(std::time::Duration::from_secs(20));
    if auth == "bearer" {
        req = req.header("Authorization", format!("Bearer {}", cfg.api_key));
    } else {
        req = req.header("authorization", cfg.api_key.clone());
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return error_report(&format!("请求失败: {}", e));
        }
    };
    let status = resp.status();
    let body: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return error_report(&format!("解析响应失败 (HTTP {}): {}", status, e));
        }
    };

    if body.get("code").and_then(|c| c.as_i64()) != Some(200) {
        let msg = body
            .get("msg")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown")
            .to_string();
        return error_report(&format!("接口返回错误: {}", msg));
    }

    let data = body.get("data");
    let plan = data
        .and_then(|d| d.get("level"))
        .and_then(|l| l.as_str())
        .map(|s| s.to_string());

    let limits = data
        .and_then(|d| d.get("limits"))
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();

    let mut items: Vec<(u8, QuotaItem)> = Vec::new();
    for lim in &limits {
        let typ = lim.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let unit = lim.get("unit").and_then(|u| u.as_i64()).unwrap_or(0);
        let number = lim.get("number").and_then(|n| n.as_i64()).unwrap_or(0);

        let (order, label, sub): (u8, &str, String) = match typ {
            "CREDIT_LIMIT" | "TOKENS_LIMIT" if unit == 3 => {
                (0, "滚动剩余", "5 小时窗口".to_string())
            }
            "CREDIT_LIMIT" | "TOKENS_LIMIT" if unit == 6 => {
                (1, "每周剩余", "每周窗口".to_string())
            }
            "TIME_LIMIT" => (2, "每月剩余", "工具调用".to_string()),
            "CREDIT_LIMIT" | "TOKENS_LIMIT" => (
                3,
                "剩余额度",
                format!("unit {} × {}", unit, number),
            ),
            _ => continue,
        };

        let used_pct = lim
            .get("percentage")
            .and_then(|p| p.as_f64())
            .map(|p| p.clamp(0.0, 100.0));
        let total = lim.get("usage").and_then(|v| v.as_f64());
        let current = lim.get("currentValue").and_then(|v| v.as_f64());
        let remaining = lim.get("remaining").and_then(|v| v.as_f64());
        let reset_at = lim
            .get("nextResetTime")
            .and_then(|v| v.as_i64())
            .map(|v| if v < 10_000_000_000 { v * 1000 } else { v });

        // Some responses omit `percentage`; derive it from currentValue / usage.
        let used_pct = used_pct.or_else(|| match (current, total) {
            (Some(c), Some(t)) if t > 0.0 => Some((c / t * 100.0).clamp(0.0, 100.0)),
            _ => None,
        });
        // Some responses omit `remaining`; derive it from total - used.
        let remaining = remaining.or_else(|| match (total, current) {
            (Some(t), Some(c)) => Some((t - c).max(0.0)),
            _ => None,
        });
        let remaining_pct = match (remaining, total) {
            (Some(r), Some(t)) if t > 0.0 => Some((r / t * 100.0).clamp(0.0, 100.0)),
            _ => used_pct.map(|u| (100.0 - u).clamp(0.0, 100.0)),
        };

        items.push((
            order,
            QuotaItem {
                label: label.to_string(),
                sub: Some(sub),
                remaining_pct,
                used_pct,
                remaining,
                total: total.or(current.map(|c| c + remaining.unwrap_or(0.0))),
                reset_at,
            },
        ));
    }
    items.sort_by_key(|(order, _)| *order);
    let items: Vec<QuotaItem> = items.into_iter().map(|(_, item)| item).collect();

    if items.is_empty() {
        return error_report(
            "鉴权成功但没有额度数据：请确认使用的是 Coding Plan 套餐 Key（团队版还需额外请求头，暂不支持）",
        );
    }

    let headline = items
        .iter()
        .filter_map(|i| i.remaining_pct)
        .fold(None::<f64>, |acc, v| match acc {
            Some(a) => Some(a.min(v)),
            None => Some(v),
        })
        .or(items[0].remaining);

    ProviderReport {
        id: "glm_zcode".into(),
        name: "ZCode".into(),
        kind: "window".into(),
        source: "official".into(),
        ok: true,
        error: None,
        items,
        balance: None,
        granted_balance: None,
        currency: None,
        headline,
        plan,
        today_requests: None,
        today_tokens: None,
        usage_error: None,
        usage_unauthorized: false,
        updated_at: now_ms(),
    }
}

fn error_report(msg: &str) -> ProviderReport {
    ProviderReport {
        id: "glm_zcode".into(),
        name: "ZCode".into(),
        kind: "window".into(),
        source: "official".into(),
        ok: false,
        error: Some(msg.into()),
        items: vec![],
        balance: None,
        granted_balance: None,
        currency: None,
        headline: None,
        plan: None,
        today_requests: None,
        today_tokens: None,
        usage_error: None,
        usage_unauthorized: false,
        updated_at: now_ms(),
    }
}