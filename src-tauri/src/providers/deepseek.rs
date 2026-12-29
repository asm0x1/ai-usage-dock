use super::super::history::{now_ms, ProviderReport};
use crate::config::DeepseekConfig;
use serde_json::Value;

const PLATFORM_BASE: &str = "https://platform.deepseek.com";
const DEFAULT_API_BASE: &str = "https://api.deepseek.com";
const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36 Edg/159.0.0.0";

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn fnum(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn unum(v: &Value) -> u64 {
    fnum(v).map(|f| if f.is_finite() && f > 0.0 { f as u64 } else { 0 }).unwrap_or(0)
}

/// Local "today" midnight as unix seconds. The platform API takes `tz=28800`
/// (UTC+8) and all of our users are in China, so the day boundary is UTC+8 too.
fn today_start_unix() -> i64 {
    const TZ: i64 = 8 * 3600;
    let now = now_ms() / 1000;
    let shifted = now + TZ;
    shifted - shifted.rem_euclid(86400) - TZ
}

/// DeepSeek official API key balance: GET {base}/user/balance
async fn fetch_balance(api_base: &str, api_key: &str) -> Result<(f64, Option<f64>), String> {
    if api_key.trim().is_empty() || api_key.trim().starts_with('<') {
        return Err("未配置 API Key".into());
    }
    let url = format!("{}/user/balance", api_base.trim_end_matches('/'));
    let resp = client()
        .get(&url)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", api_key.trim()))
        .send()
        .await
        .map_err(|e| format!("请求失败: {}", e))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析响应失败 (HTTP {}): {}", status, e))?;
    if !status.is_success() {
        let msg = body
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .or_else(|| body.get("msg").and_then(|m| m.as_str()))
            .unwrap_or("unknown");
        return Err(format!("HTTP {}: {}", status.as_u16(), msg));
    }
    let infos = body
        .get("balance_infos")
        .and_then(|b| b.as_array())
        .cloned()
        .unwrap_or_default();
    // Prefer CNY, otherwise the first currency returned.
    let pick = infos
        .iter()
        .find(|i| i.get("currency").and_then(|c| c.as_str()) == Some("CNY"))
        .or_else(|| infos.first())
        .ok_or_else(|| "响应中没有余额信息".to_string())?;
    let total = pick
        .get("total_balance")
        .and_then(fnum)
        .ok_or_else(|| "余额字段解析失败".to_string())?;
    let granted = pick.get("granted_balance").and_then(fnum);
    Ok((total, granted))
}

/// Account summary via the platform web token (fallback balance when the API key is absent).
async fn fetch_summary_balance(token: &str) -> Result<(f64, Option<f64>), String> {
    let url = format!("{}/api/v0/users/get_user_summary", PLATFORM_BASE);
    let resp = client()
        .get(&url)
        .header("User-Agent", WEB_UA)
        .header("Accept", "*/*")
        .header("Referer", "https://platform.deepseek.com/usage")
        .header("Authorization", format!("Bearer {}", token))
        .header("x-client-bundle-id", "com.deepseek.chat")
        .header("x-client-locale", "zh_CN")
        .header("x-client-platform", "web")
        .header("x-client-timezone-offset", "28800")
        .header("x-client-version", "1.0.0")
        .send()
        .await
        .map_err(|e| format!("请求失败: {}", e))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析响应失败 (HTTP {}): {}", status, e))?;
    let code = body.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
    if status.as_u16() == 401 || status.as_u16() == 403 || code == 40002 || code == 40003 {
        return Err("unauthorized".into());
    }
    if code != 0 {
        return Err(body
            .get("msg")
            .and_then(|m| m.as_str())
            .unwrap_or("获取账户信息失败")
            .to_string());
    }
    let biz = body.get("data").and_then(|d| d.get("biz_data"));
    let mut total = 0.0;
    let mut granted = 0.0;
    let mut found = false;
    for key in ["normal_wallets", "bonus_wallets"] {
        if let Some(arr) = biz.and_then(|b| b.get(key)).and_then(|w| w.as_array()) {
            for w in arr {
                let is_cny = w
                    .get("currency")
                    .and_then(|c| c.as_str())
                    .map(|c| c.eq_ignore_ascii_case("CNY"))
                    .unwrap_or(true);
                if !is_cny {
                    continue;
                }
                if let Some(b) = w.get("balance").and_then(fnum) {
                    found = true;
                    total += b;
                    if key == "bonus_wallets" {
                        granted += b;
                    }
                }
            }
        }
    }
    if !found {
        return Err("响应中没有钱包信息".into());
    }
    Ok((total, if granted > 0.0 { Some(granted) } else { None }))
}

enum TodayError {
    Unauthorized(String),
    Other(String),
}

/// Today's request count + token usage from the DeepSeek platform usage page API.
/// GET /api/v0/usage/by_api_key/amount?start=..&end=..&tz=28800  (needs the web login token)
async fn fetch_today_usage(token: &str) -> Result<(u64, u64), TodayError> {
    let start = today_start_unix();
    let end = start + 86400;
    let url = format!(
        "{}/api/v0/usage/by_api_key/amount?start={}&end={}&tz=28800",
        PLATFORM_BASE, start, end
    );
    let resp = client()
        .get(&url)
        .header("User-Agent", WEB_UA)
        .header("Accept", "*/*")
        .header("Referer", "https://platform.deepseek.com/usage")
        .header("Authorization", format!("Bearer {}", token))
        .header("x-client-bundle-id", "com.deepseek.chat")
        .header("x-client-locale", "zh_CN")
        .header("x-client-platform", "web")
        .header("x-client-timezone-offset", "28800")
        .header("x-client-version", "1.0.0")
        .send()
        .await
        .map_err(|e| TodayError::Other(format!("请求失败: {}", e)))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| TodayError::Other(format!("解析响应失败 (HTTP {}): {}", status, e)))?;
    let code = body.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
    let msg = body
        .get("msg")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    if status.as_u16() == 401
        || status.as_u16() == 403
        || code == 40002
        || code == 40003
        || msg.contains("登录")
        || msg.contains("Token")
    {
        return Err(TodayError::Unauthorized(
            "DeepSeek 网页登录态已失效，请重新连接".into(),
        ));
    }
    if !status.is_success() || code != 0 {
        return Err(TodayError::Other(format!(
            "今日用量接口返回错误: HTTP {} {}",
            status.as_u16(),
            if msg.is_empty() { "unknown" } else { &msg }
        )));
    }

    let mut requests: u64 = 0;
    let mut tokens: u64 = 0;
    let series = body
        .get("data")
        .and_then(|d| d.get("biz_data"))
        .and_then(|b| b.get("series"))
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    for s in &series {
        let buckets = s
            .get("buckets")
            .and_then(|b| b.as_array())
            .cloned()
            .unwrap_or_default();
        for b in &buckets {
            let Some(usage) = b.get("usage") else { continue };
            if let Some(obj) = usage.as_object() {
                requests += unum(obj.get("REQUEST").unwrap_or(&Value::Null));
                tokens += unum(obj.get("PROMPT_CACHE_HIT_TOKEN").unwrap_or(&Value::Null));
                tokens += unum(obj.get("PROMPT_CACHE_MISS_TOKEN").unwrap_or(&Value::Null));
                tokens += unum(obj.get("RESPONSE_TOKEN").unwrap_or(&Value::Null));
            }
        }
    }
    Ok((requests, tokens))
}

/// Verify a captured DeepSeek platform web token by querying today's usage once.
pub async fn verify_usage_token(token: &str) -> Result<(u64, u64), String> {
    match fetch_today_usage(token.trim()).await {
        Ok(v) => Ok(v),
        Err(TodayError::Unauthorized(m)) | Err(TodayError::Other(m)) => Err(m),
    }
}

fn fmt_credits(v: Option<f64>, currency: &str) -> String {
    v.map(|x| format!("{}{:.2}", if currency.is_empty() { "¥" } else { currency }, x))
        .unwrap_or_default()
}

pub async fn fetch(cfg: &DeepseekConfig) -> ProviderReport {
    let api_base = cfg
        .base
        .clone()
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string());
    let usage_token = cfg.usage_token.clone().unwrap_or_default();
    let usage_token = usage_token.trim().trim_start_matches("Bearer ").trim().to_string();

    // 1) Balance via API key; fall back to the web token's summary when needed.
    let mut balance_res = fetch_balance(&api_base, &cfg.api_key).await;
    if balance_res.is_err() && !usage_token.is_empty() {
        match fetch_summary_balance(&usage_token).await {
            Ok(v) => balance_res = Ok(v),
            Err(e) => {
                if e == "unauthorized" && balance_res.is_err() {
                    // Keep the API-key error, usage_error will mention expiry.
                }
            }
        }
    }

    // 2) Today's requests/tokens via web token.
    let mut today_requests = None;
    let mut today_tokens = None;
    let mut usage_error = None;
    let mut usage_unauthorized = false;
    if usage_token.is_empty() {
        usage_error = Some("未连接 DeepSeek 平台登录态".into());
    } else {
        match fetch_today_usage(&usage_token).await {
            Ok((r, t)) => {
                today_requests = Some(r);
                today_tokens = Some(t);
            }
            Err(TodayError::Unauthorized(m)) => {
                usage_error = Some(m);
                usage_unauthorized = true;
            }
            Err(TodayError::Other(m)) => {
                usage_error = Some(m);
            }
        }
    }

    let (balance, granted, currency) = match &balance_res {
        Ok((total, granted)) => (Some(*total), *granted, Some("¥".to_string())),
        Err(_) => (None, None, Some("¥".to_string())),
    };
    let ok = balance_res.is_ok() || today_requests.is_some();
    let error = if balance_res.is_err() {
        Some(match &balance_res {
            Err(e) => format!("余额获取失败: {}", e),
            _ => String::new(),
        })
    } else {
        None
    };

    ProviderReport {
        id: "deepseek".into(),
        name: "DeepSeek".into(),
        kind: "balance".into(),
        source: "official".into(),
        ok,
        error,
        items: vec![],
        balance,
        granted_balance: granted,
        currency,
        headline: balance,
        plan: None,
        today_requests,
        today_tokens,
        usage_error,
        usage_unauthorized,
        updated_at: now_ms(),
    }
}

#[allow(dead_code)]
pub fn describe(report: &ProviderReport) -> String {
    format!(
        "余额 {} · 今日请求 {} · 今日 Tokens {}",
        fmt_credits(report.balance, "¥"),
        report.today_requests.map(|v| v.to_string()).unwrap_or_else(|| "--".into()),
        report.today_tokens.map(|v| v.to_string()).unwrap_or_else(|| "--".into()),
    )
}