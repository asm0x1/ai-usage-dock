use super::super::history::{now_ms, ProviderReport, QuotaItem};
use crate::config::HttpProbeConfig;

/// Fallback UA for legacy configs saved before we captured the real browser UA.
/// (WorkBuddy binds its session to the User-Agent / client hints it was created with,
/// so a request with reqwest's default UA gets "invalid_token" even with valid cookies.)
pub const DEFAULT_WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36 Edg/159.0.0.0";

/// Generic HTTP probe for providers without official APIs.
/// Extracts numbers from the JSON response via configurable paths
/// like "data.total" or "data.limits[0].remaining".
pub async fn fetch(id: &str, cfg: &HttpProbeConfig) -> ProviderReport {
    let name = cfg.name.clone().unwrap_or_else(|| id.into());
    let url = cfg.url.trim().to_string();
    if url.is_empty() || url.starts_with('<') {
        return error_report(id, &name, "尚未配置接口地址");
    }

    let method = cfg.method.clone().unwrap_or_else(|| "GET".into());
    let client = reqwest::Client::new();
    let req = if method.eq_ignore_ascii_case("POST") {
        client.post(&url)
    } else {
        client.get(&url)
    };
    let mut req = req.timeout(std::time::Duration::from_secs(20));

    let has_header = |name: &str| cfg.headers.keys().any(|k| k.eq_ignore_ascii_case(name));
    for (k, v) in &cfg.headers {
        if !v.is_empty() && !v.starts_with('<') {
            req = req.header(k, v);
        }
    }
    // Replay browser-like defaults for configs that predate header capture.
    if !has_header("user-agent") {
        req = req.header("User-Agent", DEFAULT_WEB_UA);
    }
    if !has_header("accept") {
        req = req.header("Accept", "application/json, text/plain, */*");
    }
    if method.eq_ignore_ascii_case("POST") {
        if !has_header("content-type") {
            req = req.header("Content-Type", "application/json");
        }
        let body = cfg
            .body_template
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("{}");
        req = req.body(body.to_string());
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return error_report(id, &name, &format!("请求失败: {}", e)),
    };
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        let detail = server_message(&text);
        let hint = match status.as_u16() {
            401 | 403 => {
                if cfg.capture_mode.as_deref() == Some("session") {
                    "会话已过期或请求头不完整，请点击卡片上的「重新连接」登录刷新"
                } else {
                    "鉴权失败：Cookie 或请求头不完整（需要与登录浏览器一致的 User-Agent 等），请重新连接"
                }
            }
            404 => "接口地址不存在",
            429 => "请求过于频繁或被风控拦截，请稍后重试",
            _ => "服务端错误",
        };
        let msg = if detail.is_empty() {
            format!("HTTP {}: {}", status.as_u16(), hint)
        } else {
            format!("HTTP {}: {}（{}）", status.as_u16(), hint, detail)
        };
        return error_report(id, &name, &msg);
    }
    let body: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_report(id, &name, &format!("响应不是 JSON: {}", e)),
    };

    // If no extraction paths configured, dump the top-level keys to help the user.
    let has_any_path = cfg.total_path.is_some()
        || cfg.remaining_path.is_some()
        || cfg.remaining_pct_path.is_some()
        || cfg.used_path.is_some();
    if !has_any_path {
        let keys = body
            .as_object()
            .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
            .unwrap_or_else(|| "(非对象响应)".into());
        return error_report(
            id,
            &name,
            &format!("接口通了，但还没配字段路径。响应顶层字段: {}。请在面板/配置文件里填写 remaining_path 等路径", keys),
        );
    }

    let total = path_get(&body, cfg.total_path.as_deref());
    let remaining = path_get(&body, cfg.remaining_path.as_deref());
    let used = path_get(&body, cfg.used_path.as_deref());
    let remaining_pct = path_get(&body, cfg.remaining_pct_path.as_deref());
    let reset_at = path_get(&body, cfg.reset_path.as_deref()).map(|v| v as i64);

    let rp = match (remaining_pct, remaining, total) {
        (Some(p), _, _) => Some(p.clamp(0.0, 100.0)),
        (None, Some(r), Some(t)) if t > 0.0 => Some((r / t * 100.0).clamp(0.0, 100.0)),
        (None, Some(r), None) => match used {
            Some(u) if u + r > 0.0 => Some((r / (u + r) * 100.0).clamp(0.0, 100.0)),
            _ => None,
        },
        _ => None,
    };

    if rp.is_none() && remaining.is_none() {
        let detail = server_message(&body.to_string());
        let extra = if detail.is_empty() {
            String::new()
        } else {
            format!("（服务端返回: {}）", detail)
        };
        return error_report(
            id,
            &name,
            &format!("字段路径没取到数值：请对照接口返回结构检查路径写法{}", extra),
        );
    }

    let used_pct = rp.map(|p| (100.0 - p).clamp(0.0, 100.0));
    let unit = cfg.unit_label.clone().unwrap_or_else(|| "积分".into());
    let label = format!("剩余{}", unit);

    ProviderReport {
        id: id.into(),
        name,
        kind: "credits".into(),
        source: "unofficial".into(),
        ok: true,
        error: None,
        items: vec![QuotaItem {
            label,
            sub: Some("当前周期".into()),
            remaining_pct: rp,
            used_pct,
            remaining,
            total: total.or(used.map(|u| u + remaining.unwrap_or(0.0))),
            reset_at,
        }],
        balance: None,
        granted_balance: None,
        currency: None,
        headline: rp.or(remaining),
        plan: None,
        today_requests: None,
        today_tokens: None,
        usage_error: None,
        usage_unauthorized: false,
        updated_at: now_ms(),
    }
}

/// Pull a human-readable message out of an error body (JSON or raw).
fn server_message(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
        let mut parts: Vec<String> = Vec::new();
        for key in ["msg", "message", "error_description", "error"] {
            if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
                if !s.is_empty() && !parts.iter().any(|p| p == s) {
                    parts.push(s.to_string());
                }
            }
        }
        if let Some(data_msg) = v
            .get("data")
            .and_then(|d| d.get("msg"))
            .and_then(|x| x.as_str())
        {
            if !data_msg.is_empty() && !parts.iter().any(|p| p == data_msg) {
                parts.push(data_msg.to_string());
            }
        }
        if !parts.is_empty() {
            let joined = parts.join(" / ");
            return joined.chars().take(120).collect();
        }
    }
    t.chars().take(120).collect()
}

fn error_report(id: &str, name: &str, msg: &str) -> ProviderReport {
    ProviderReport {
        id: id.into(),
        name: name.into(),
        kind: "credits".into(),
        source: "unofficial".into(),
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

/// Tiny path getter: supports "a.b[2].c" (also "a.b.2.c").
fn path_get(body: &serde_json::Value, path: Option<&str>) -> Option<f64> {
    let p = path?.trim().trim_start_matches("$.").trim_start_matches('.').trim_start_matches(' ');
    if p.is_empty() {
        return None;
    }
    let mut cur = body;
    // split on . or [n]
    let mut re = |s: &str| {
        let s = s.trim();
        if let Ok(i) = s.parse::<usize>() {
            cur = cur.get(i)?;
        } else {
            cur = cur.get(s)?;
        }
        Some(())
    };
    let mut it = p.split('.');
    while let Some(seg) = it.next() {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        if seg.ends_with(']') && seg.contains('[') {
            let (key, idx) = seg.split_once('[')?;
            if !key.is_empty() {
                re(key)?;
            }
            re(idx.trim_end_matches(']'))?;
        } else {
            re(seg)?;
        }
    }
    match cur {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().trim_end_matches('%').parse().ok(),
        _ => None,
    }
}