use crate::providers::Overview;
use tauri::menu::{Menu, MenuItemBuilder, PredefinedMenuItem};
use tauri::{AppHandle, Wry};

const TRAY_ID: &str = "main-tray";

/// Short prefix letter(s) per provider id.
fn prefix_of(id: &str) -> &'static str {
    match id {
        "glm_zcode" => "Z",
        "deepseek" => "D",
        "workbuddy" => "W",
        _ => "?",
    }
}

fn level_color(level: &str) -> (u8, u8, u8) {
    match level {
        "good" => (52, 199, 89),
        "warn" => (255, 159, 10),
        "danger" => (255, 69, 58),
        _ => (142, 142, 147),
    }
}

/// Tray text + level: show the tightest provider, e.g. "Z 68%" or "D ¥66".
fn tray_text(ov: Option<&Overview>) -> (String, String) {
    let Some(ov) = ov else {
        return ("AI?".into(), "unknown".into());
    };
    let mut best: Option<&crate::providers::ProviderOverview> = None;
    for p in &ov.providers {
        if p.remaining_pct.is_none() && p.balance.is_none() {
            continue;
        }
        let score = p.remaining_pct.unwrap_or(50.0);
        if best.map(|b| score < b.remaining_pct.unwrap_or(50.0)).unwrap_or(true) {
            best = Some(p);
        }
    }
    match best {
        Some(p) => {
            if p.id == "glm_zcode" {
                if let Some(tight) = p
                    .items
                    .iter()
                    .filter(|i| i.remaining_pct.is_some() || i.used_pct.is_some())
                    .min_by(|a, b| {
                        a.remaining_pct
                            .partial_cmp(&b.remaining_pct)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                {
                    let text = match ov.glm_display_mode.as_str() {
                        "used_pct" => {
                            let u = tight
                                .used_pct
                                .or_else(|| tight.remaining_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)))
                                .unwrap_or(0.0);
                            format!("Z {:.0}%", u)
                        }
                        "remaining_value" => format!("Z {:.0}", tight.remaining.unwrap_or(0.0)),
                        _ => format!("Z {:.0}%", tight.remaining_pct.unwrap_or(0.0)),
                    };
                    return (text, p.level.clone());
                }
            }
            let text = if p.kind == "balance" {
                let b = p.balance.unwrap_or(0.0);
                if b >= 100.0 {
                    format!("{} ¥{:.0}", prefix_of(&p.id), b)
                } else {
                    format!("{} ¥{:.1}", prefix_of(&p.id), b)
                }
            } else {
                format!(
                    "{} {:.0}%",
                    prefix_of(&p.id),
                    p.remaining_pct.unwrap_or(0.0)
                )
            };
            (text, p.level.clone())
        }
        None => ("AI?".into(), "unknown".into()),
    }
}

fn render_icon(text: &str, level: &str) -> tauri::image::Image<'static> {
    #[cfg(target_os = "macos")]
    let (r, g, b) = (0u8, 0u8, 0u8);
    #[cfg(not(target_os = "macos"))]
    let (r, g, b) = level_color(level);
    let (rgba, w, h) = crate::font::render_text_rgba(text, 2, r, g, b);
    tauri::image::Image::new_owned(rgba, w, h)
}

fn fmt_pct(v: Option<f64>) -> String {
    match v {
        Some(p) => format!("{:.0}%", p),
        None => "--".into(),
    }
}

fn fmt_ms(ms: i64) -> String {
    let now = crate::history::now_ms();
    let diff = (ms - now).max(0) / 1000; // seconds
    if diff >= 86400 {
        format!("{}天后", diff / 86400)
    } else if diff >= 3600 {
        format!("{}h后", diff / 3600)
    } else if diff >= 60 {
        format!("{}m后", diff / 60)
    } else {
        "即将".into()
    }
}

fn provider_menu_text(
    p: Option<&crate::providers::ProviderOverview>,
    fallback_name: &str,
    glm_mode: &str,
) -> String {
    match p {
        None => format!("{} · 未配置", fallback_name),
        Some(p) if !p.ok => {
            let err = p.error.clone().unwrap_or_else(|| "请求失败".into());
            let short: String = err.chars().take(40).collect();
            format!("{} · {}", p.name, short)
        }
        Some(p) if p.kind == "balance" => {
            let cur = p.currency.clone().unwrap_or_else(|| "".into());
            let b = p.balance.map(|v| format!("{}{:.2}", cur, v)).unwrap_or_else(|| "--".into());
            let days = p
                .days_left
                .map(|d| format!(" · 约可用 {:.0} 天", d.min(9999.0)))
                .unwrap_or_default();
            format!("{} · {}{}", p.name, b, days)
        }
        Some(p) => {
            let parts: Vec<String> = p
                .items
                .iter()
                .map(|i| {
                    let reset = i.reset_at.map(|t| format!(" ({})", fmt_ms(t))).unwrap_or_default();
                    if p.id == "glm_zcode" {
                        let used_pct = i.used_pct.or_else(|| {
                            i.remaining_pct.map(|r| (100.0 - r).clamp(0.0, 100.0))
                        });
                        return match glm_mode {
                            "used_pct" => format!(
                                "{}已用 {}{}",
                                i.label.replace("剩余", "用量"),
                                fmt_pct(used_pct),
                                reset
                            ),
                            "remaining_pct" => {
                                format!("{}剩余 {}{}", i.label, fmt_pct(i.remaining_pct), reset)
                            }
                            _ => {
                                let rem = i
                                    .remaining
                                    .map(|v| {
                                        if i.total.unwrap_or(0.0) > 0.0 {
                                            format!(" {:.0}/{:.0}", v, i.total.unwrap_or(0.0))
                                        } else {
                                            format!(" {:.0}", v)
                                        }
                                    })
                                    .unwrap_or_default();
                                format!("{}剩余 {}{}{}", i.label, fmt_pct(i.remaining_pct), rem, reset)
                            }
                        };
                    }
                    let rem = i
                        .remaining
                        .map(|v| {
                            if i.total.unwrap_or(0.0) > 0.0 {
                                format!(" {:.0}/{:.0}", v, i.total.unwrap_or(0.0))
                            } else {
                                format!(" {:.0}", v)
                            }
                        })
                        .unwrap_or_default();
                    format!("{} {}{}{}", i.label, fmt_pct(i.remaining_pct), rem, reset)
                })
                .collect();
            if parts.is_empty() {
                format!("{} · 无数据", p.name)
            } else {
                format!("{} · {}", p.name, parts.join(" · "))
            }
        }
    }
}

pub fn build_menu(app: &AppHandle<Wry>, ov: Option<&Overview>) -> Menu<Wry> {
    let providers = ov.map(|o| &o.providers);
    let glm_mode = ov.map(|o| o.glm_display_mode.as_str()).unwrap_or("remaining_value");

    let ids: [(&str, &str); 3] = [
        ("glm_zcode", "ZCode"),
        ("deepseek", "DeepSeek"),
        ("workbuddy", "WorkBuddy"),
    ];
    let mut info_items: Vec<MenuItemBuilderItem> = Vec::new();
    for (id, name) in ids {
        let p = providers.and_then(|ps| ps.iter().find(|p| p.id == id));
        let text = provider_menu_text(p, name, glm_mode);
        if let Ok(item) = MenuItemBuilder::with_id(format!("info-{}", id), text)
            .enabled(false)
            .build(app)
        {
            info_items.push(item);
        }
    }

    let sep1 = PredefinedMenuItem::separator(app).ok();
    let refresh = MenuItemBuilder::with_id("refresh", "刷新数据").build(app).ok();
    let toggle = MenuItemBuilder::with_id("toggle", "打开面板").build(app).ok();
    let toggle_mini = MenuItemBuilder::with_id("toggle-mini", "显示 / 隐藏悬浮窗").build(app).ok();
    let sep2 = PredefinedMenuItem::separator(app).ok();
    let quit = MenuItemBuilder::with_id("quit", "退出").build(app).ok();

    let mut refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = Vec::new();
    for it in &info_items {
        refs.push(it);
    }
    if let Some(s) = sep1.as_ref() {
        refs.push(s);
    }
    if let Some(i) = refresh.as_ref() {
        refs.push(i);
    }
    if let Some(i) = toggle.as_ref() {
        refs.push(i);
    }
    if let Some(i) = toggle_mini.as_ref() {
        refs.push(i);
    }
    if let Some(s) = sep2.as_ref() {
        refs.push(s);
    }
    if let Some(i) = quit.as_ref() {
        refs.push(i);
    }

    Menu::with_items(app, &refs).expect("failed to build tray menu")
}

type MenuItemBuilderItem = tauri::menu::MenuItem<Wry>;

pub fn update(app: &AppHandle<Wry>, ov: &Overview) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let (text, level) = tray_text(Some(ov));
    let _ = tray.set_icon(Some(render_icon(&text, &level)));
    let menu = build_menu(app, Some(ov));
    let _ = tray.set_menu(Some(menu));
}

pub fn initial(app: &AppHandle<Wry>) {
    let (text, level) = tray_text(None);
    let icon = render_icon(&text, &level);
    let menu = build_menu(app, None);

    let builder = tauri::tray::TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("AI 用量总览 - 点击打开面板")
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "refresh" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    crate::do_poll(&app).await;
                });
            }
            "toggle" => crate::toggle_window(app),
            "toggle-mini" => crate::mini::toggle(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                button_state: tauri::tray::MouseButtonState::Up,
                ..
            } = event
            {
                crate::toggle_window(tray.app_handle());
            }
        });
    #[cfg(target_os = "macos")]
    let builder = builder.icon_as_template(true);
    if let Err(e) = builder.build(app) {
        eprintln!("tray init failed: {}", e);
    }
}
