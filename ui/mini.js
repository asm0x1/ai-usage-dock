// 桌面悬浮缩略窗：只读展示 Agent 状态与三家提供商的关键用量，
// 点击打开现有详细面板（main），不在这里做任何编辑/配置。
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const AGENT = {
  thinking: "正在思考",
  tool: "执行工具",
  waiting: "等待授权",
  done: "思考完成",
  idle: "空闲",
};

let ov = null;
let agent = null;

function esc(s) {
  return String(s == null ? "" : s)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function provider(id) {
  return ((ov && ov.providers) || []).find((p) => p.id === id) || null;
}

function fmtPct(v) {
  if (v == null || isNaN(v)) return "--";
  const r = Math.round(v * 10) / 10;
  return (Number.isInteger(r) ? r : r.toFixed(1)) + "%";
}

function fmtInt(v) {
  if (v == null || isNaN(v)) return "--";
  return Number(v).toLocaleString("en-US", { maximumFractionDigits: 0 });
}

function fmtNum(v) {
  if (v == null || isNaN(v)) return "--";
  const r = Math.round(v * 10) / 10;
  return Number.isInteger(r) ? String(r) : r.toFixed(1);
}

function row(label, valHtml, title) {
  return (
    `<div class="row"${title ? ` title="${esc(title)}"` : ""}>` +
    `<span class="row-label">${label}</span>` +
    `<span class="row-val">${valHtml}</span></div>`
  );
}

/* ── Agent header ─────────────────────────────────────────── */
function renderAgent() {
  const a = agent;
  const st = a && AGENT[a.state] ? a.state : "idle";
  $("card").className = "card st-" + st;
  $("dot").className = "dot " + st + (a && a.stale ? " stale" : "");
  $("state").textContent = AGENT[st];

  let extra = "";
  let title = "";
  if ((st === "tool" || st === "waiting") && a && (a.tool || a.detail)) {
    extra = (a.tool || "工具") + (a.detail ? " · " + a.detail : "");
    title = extra;
  } else if (a && a.project) {
    extra = "项目 · " + a.project;
    title = extra;
  } else if (a && a.ts) {
    extra = st === "done" ? "最近一轮完成" : "";
  } else if (a && a.hook_installed) {
    extra = "等待 ZCode 会话";
  } else if (a) {
    extra = "未安装 ZCode 钩子";
  }
  const ex = $("extra");
  ex.textContent = extra;
  ex.title = title;
}

/* ── Provider rows ────────────────────────────────────────── */
function renderZcode(p) {
  if (!p) return row("ZCode", '<span class="na">未配置</span>');
  if (!p.ok) return row("ZCode", '<span class="na fail">获取失败</span>', p.error || "");
  const mode = (ov && ov.glm_display_mode) || "remaining_value";
  const threshold = (ov && ov.alert_threshold_pct) || 20;
  const order = ["滚动剩余", "每周剩余", "每月剩余"];
  const short = { 滚动剩余: "滚动", 每周剩余: "每周", 每月剩余: "每月" };
  const toks = [];
  for (const lab of order) {
    const it = (p.items || []).find((x) => x.label === lab);
    if (!it) continue;
    const remPct =
      it.remaining_pct != null ? it.remaining_pct : it.used_pct != null ? 100 - it.used_pct : null;
    const usedPct =
      it.used_pct != null ? it.used_pct : remPct != null ? 100 - remPct : null;
    const remAbs =
      it.remaining != null ? it.remaining : (it.total != null && remPct != null ? it.total * remPct / 100 : null);
    let cls, val;
    if (mode === "used_pct") {
      cls = usedPct != null ? (usedPct >= 100 ? "full" : usedPct >= 85 ? "warn" : "") : "";
      val = fmtPct(usedPct);
    } else if (mode === "remaining_pct") {
      cls = remPct != null ? (remPct < threshold ? "full" : remPct < 50 ? "warn" : "") : "";
      val = fmtPct(remPct);
    } else {
      cls = remPct != null ? (remPct < threshold ? "full" : remPct < 50 ? "warn" : "") : "";
      val = remAbs != null ? fmtNum(remAbs) : fmtPct(remPct);
    }
    toks.push(`<span class="win ${cls}">${short[lab]} ${val}</span>`);
  }
  if (!toks.length) return row("ZCode", '<span class="na">暂无数据</span>');
  const tip =
    mode === "used_pct" ? "ZCode 使用量百分比（滚动 / 每周 / 每月）" :
    mode === "remaining_pct" ? "ZCode 剩余百分比（滚动 / 每周 / 每月）" :
    "ZCode 剩余数量（滚动 / 每周 / 每月）";
  return row("ZCode", toks.join(""), tip);
}

function renderDeepseek(p) {
  if (!p) return row("DeepSeek", '<span class="na">未配置</span>');
  const parts = [];
  if (p.balance != null) {
    const low = p.balance < 5;
    parts.push(
      `<span class="num ${low ? "low" : ""}">${esc(p.currency || "¥")}${Number(p.balance).toFixed(2)}</span>`
    );
  }
  if (p.today_tokens != null || p.today_requests != null) {
    const bits = [];
    if (p.today_requests != null) bits.push(`${fmtInt(p.today_requests)} 次`);
    if (p.today_tokens != null) bits.push(`${fmtInt(p.today_tokens)} Tokens`);
    parts.push(`<span class="sub">今日 ${bits.join(" · ")}</span>`);
  } else if (p.balance != null) {
    parts.push('<span class="sub">今日未连接</span>');
  }
  if (!parts.length) {
    return row(
      "DeepSeek",
      `<span class="na ${p.error ? "fail" : ""}">${p.error ? "获取失败" : "未连接"}</span>`,
      p.error || ""
    );
  }
  return row("DeepSeek", parts.join(""), p.error || "DeepSeek 余额与今日用量");
}

function renderWorkbuddy(p) {
  if (!p) return row("WorkBuddy", '<span class="na">未连接</span>');
  if (!p.ok) {
    const txt = p.session_expired ? "登录态已过期" : p.configured ? "获取失败" : "未连接";
    return row("WorkBuddy", `<span class="na warn">${txt}</span>`, p.error || "");
  }
  const it = (p.items || [])[0];
  const rem = it && it.remaining != null ? it.remaining : null;
  if (rem == null) return row("WorkBuddy", '<span class="na">暂无数据</span>', p.error || "");
  const pct = it && it.remaining_pct != null ? `<span class="sub">余 ${fmtPct(it.remaining_pct)}</span>` : "";
  return row(
    "WorkBuddy",
    `<span class="num">${fmtNum(rem)}</span><span class="unit">积分</span>${pct}`,
    "WorkBuddy 剩余积分"
  );
}

function renderRows() {
  $("rows").innerHTML =
    renderZcode(provider("glm_zcode") || provider("glm")) +
    renderDeepseek(provider("deepseek")) +
    renderWorkbuddy(provider("workbuddy"));
}

/* ── wiring ───────────────────────────────────────────────── */
async function init() {
  $("btn-open").addEventListener("click", (e) => {
    e.stopPropagation();
    invoke("open_main").catch(() => {});
  });
  $("btn-hide").addEventListener("click", (e) => {
    e.stopPropagation();
    invoke("hide_mini").catch(() => {});
  });
  $("rows").addEventListener("click", () => invoke("open_main").catch(() => {}));

  try {
    agent = await invoke("get_agent_status");
  } catch (e) {}
  try {
    ov = await invoke("get_overview");
  } catch (e) {}
  renderAgent();
  renderRows();

  await listen("overview-updated", (e) => {
    ov = e.payload;
    renderRows();
  });
  await listen("agent-updated", (e) => {
    agent = e.payload;
    renderAgent();
  });
}

window.addEventListener("DOMContentLoaded", init);