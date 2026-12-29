use super::super::history::{now_ms, ProviderReport, QuotaItem};
use crate::config::GlmConfig;

/// GLM Coding Plan / ZCode quota endpoint.
/// GET {base}/api/monitor/usage/quota/limit
pub async fn fetch(cfg: &GlmConfig) -> ProviderReport {
    let base = cfg
        .base
        .clone()
        .unwrap_or_else(|| "https://open.bigmodel.cn".into());
    let auth = cfg
        .auth
        .clone()
        .unwrap_or_else(|| {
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
            return error_report(cfg, &format!("请求失败: {}", e));
        }
    };
    let status = resp.status();
    let body: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return error_report(cfg, &format!("解析响应失败 (HTTP {}): {}", status, e));
        }
    };

    if body.get("code").and_then(|c| c.as_i64()) != Some(200) {
        let msg = body
            .get("msg")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown")
            .to_string();
        return error_report(cfg, &format!("接口返回错误: {}", msg));
    }

    let limits = body
        .pointer("/data/limits")
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();

    let mut items: Vec<QuotaItem> = Vec::new();
    for lim in &limits {
        let typ = lim.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let unit = lim.get("unit").and_then(|u| u.as_i64()).unwrap_or(0);
        let number = lim.get("number").and_then(|n| n.as_i64()).unwrap_or(0);

        let label = match (typ, unit, number) {
            (t, 3, 5) if t == "CREDIT_LIMIT" || t == "TOKENS_LIMIT" => "5 小时窗口".into(),
            (t, 6, _) if t == "CREDIT_LIMIT" || t == "TOKENS_LIMIT" => "每周窗口".into(),
            ("TIME_LIMIT", _, _) => "工具调用 (月)".into(),
            (t, u, _) if t == "CREDIT_LIMIT" || t == "TOKENS_LIMIT" => {
                format!("窗口 (unit {} x {})", u, number)
            }
            _ => continue,
        };

        let used_pct = lim.get("percentage").and_then(|p| p.as_f64());
        let total = lim.get("usage").and_then(|v| v.as_f64());
        let used = lim.get("currentValue").and_then(|v| v.as_f64());
        let remaining = lim.get("remaining").and_then(|v| v.as_f64());
        let reset_at = lim
            .get("nextResetTime")
            .and_then(|v| v.as_i64());

        let remaining_pct = match used_pct {
            Some(p) => Some((100.0 - p).clamp(0.0, 100.0)),
            None => match (remaining, total) {
                (Some(r), Some(t)) if t > 0.0 => Some((r / t * 100.0).clamp(0.0, 100.0)),
                _ => None,
            },
        };

        items.push(QuotaItem {
            label,
            remaining_pct,
            remaining,
            total: total.or(used.map(|u| u + remaining.unwrap_or(0.0))),
            reset_at,
        });
    }

    if items.is_empty() {
        return error_report(
            cfg,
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
        updated_at: now_ms(),
    }
}

fn error_report(_cfg: &GlmConfig, msg: &str) -> ProviderReport {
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
        updated_at: now_ms(),
    }
}
