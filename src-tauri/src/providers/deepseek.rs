use super::super::history::{now_ms, ProviderReport};
use crate::config::DeepseekConfig;

/// Official DeepSeek balance endpoint.
/// GET {base}/user/balance  (Authorization: Bearer <key>)
pub async fn fetch(cfg: &DeepseekConfig) -> ProviderReport {
    let base = cfg
        .base
        .clone()
        .unwrap_or_else(|| "https://api.deepseek.com".into());
    let url = format!("{}/user/balance", base.trim_end_matches('/'));

    let client = reqwest::Client::new();
    let resp = match client
        .get(&url)
        .header("Authorization", format!("Bearer {}", cfg.api_key))
        .header("Accept", "application/json")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return error_report(&format!("请求失败: {}", e));
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let hint = match status.as_u16() {
            401 => "Key 无效或过期",
            _ => "服务端错误",
        };
        return error_report(&format!("HTTP {}: {}", status.as_u16(), hint));
    }
    let body: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_report(&format!("解析响应失败: {}", e)),
    };

    let infos = body
        .get("balance_infos")
        .and_then(|b| b.as_array())
        .cloned()
        .unwrap_or_default();
    let pick = |cur: &str| -> Option<f64> {
        infos
            .iter()
            .find(|i| i.get("currency").and_then(|c| c.as_str()) == Some(cur))
            .and_then(|i| i.get("total_balance"))
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
    };
    let (balance, currency) = match (pick("CNY"), pick("USD")) {
        (Some(c), _) => (Some(c), Some("CNY".into())),
        (None, Some(u)) => (Some(u), Some("USD".into())),
        _ => (None, None),
    };
    let granted = infos
        .iter()
        .find(|i| {
            i.get("currency").and_then(|c| c.as_str())
                == Some(currency.as_deref().unwrap_or("CNY"))
        })
        .and_then(|i| i.get("granted_balance"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok());

    match balance {
        Some(b) => ProviderReport {
            id: "deepseek".into(),
            name: "DeepSeek".into(),
            kind: "balance".into(),
            source: "official".into(),
            ok: true,
            error: None,
            items: vec![],
            balance: Some(b),
            granted_balance: granted,
            currency,
            headline: Some(b),
            updated_at: now_ms(),
        },
        None => error_report("响应中没有 CNY/USD 余额字段"),
    }
}

fn error_report(msg: &str) -> ProviderReport {
    ProviderReport {
        id: "deepseek".into(),
        name: "DeepSeek".into(),
        kind: "balance".into(),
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
