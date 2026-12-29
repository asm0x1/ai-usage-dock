const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const META = {
  glm_zcode: {
    name: "ZCode",
    sub: "GLM Coding Plan",
    link: "https://bigmodel.cn/coding-plan/personal/usage",
  },
  deepseek: {
    name: "DeepSeek",
    sub: "官方 API · 今日用量",
    link: "https://platform.deepseek.com/usage",
    wizardId: "deepseek_web",
  },
  workbuddy: {
    name: "WorkBuddy",
    sub: "腾讯 · 弹窗登录自动捕获",
    link: "https://www.workbuddy.cn/",
    wizardId: "workbuddy",
  },
  autoclaw: {
    name: "AutoClaw",
    sub: "智谱 · Z.AI 账号自动捕获",
    link: "https://autoclaw.zhipuai.cn/",
    wizardId: "autoclaw",
  },
};
const ORDER = ["glm_zcode", "deepseek", "workbuddy", "autoclaw"];
const GLM_WINDOWS = [
  { label: "滚动用量", sub: "5 小时窗口" },
  { label: "每周用量", sub: "每周窗口" },
  { label: "每月用量", sub: "工具调用" },
];

function $(id) {
  return document.getElementById(id);
}
function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );
}
function fmtTime(ms) {
  if (!ms) return "--";
  const d = new Date(ms);
  const p = (n) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}`;
}
function fmtAgo(sec) {
  if (sec == null) return "";
  if (sec < 2) return "刚刚";
  if (sec < 60) return `${Math.floor(sec)} 秒前`;
  if (sec < 3600) return `${Math.floor(sec / 60)} 分钟前`;
  return `${Math.floor(sec / 3600)} 小时前`;
}
function fmtCountdown(ms) {
  const diff = ms - Date.now();
  if (diff <= 0) return "即将重置";
  let s = Math.floor(diff / 1000);
  const d = Math.floor(s / 86400); s -= d * 86400;
  const h = Math.floor(s / 3600); s -= h * 3600;
  const m = Math.floor(s / 60); s -= m * 60;
  if (d > 0) return `${d} 天 ${h} 小时`;
  if (h > 0) return `${h} 小时 ${m} 分`;
  if (m > 0) return `${m} 分 ${s} 秒`;
  return `${s} 秒`;
}
function fmtResetAt(ms) {
  const d = new Date(ms);
  const now = new Date();
  const p = (n) => String(n).padStart(2, "0");
  const hm = `${p(d.getHours())}:${p(d.getMinutes())}`;
  if (d.toDateString() === now.toDateString()) return hm;
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${hm}`;
}
/** thousand-separated number, max 1 decimal */
function fmtInt(v, digits = 0) {
  if (v == null || isNaN(v)) return "--";
  return Number(v).toLocaleString("en-US", { maximumFractionDigits: digits });
}
function fmtPct(v) {
  if (v == null) return "--";
  const r = Math.round(v * 10) / 10;
  return (Number.isInteger(r) ? r.toString() : r.toFixed(1)) + "%";
}
function fmtBalance(v, cur) {
  if (v == null) return "--";
  return `${cur || "¥"}${Math.round(v * 100) / 100}`;
}
function barClassUsed(used) {
  if (used == null) return "";
  if (used >= 100) return "danger";
  if (used >= 85) return "warn";
  return "";
}
function levelText(lvl) {
  return lvl === "good" ? "充足" : lvl === "warn" ? "偏低" : lvl === "danger" ? "紧张" : "无数据";
}

let currentOverview = null;
let currentThreshold = 20;

// ───────────────────────── Agent status ─────────────────────────

const AGENT_STATES = {
  thinking: { text: "正在思考", cls: "thinking" },
  tool: { text: "执行工具", cls: "tool" },
  waiting: { text: "等待授权", cls: "waiting" },
  done: { text: "思考完成", cls: "done" },
  idle: { text: "空闲", cls: "idle" },
};
let agentStatus = null;
let agentReceivedAt = 0;
let agentNotice = "";
let agentNoticeUntil = 0;

function renderAgent() {
  const card = $("agent-card");
  const a = agentStatus;
  const st = (a && AGENT_STATES[a.state]) ? a.state : "idle";
  const info = AGENT_STATES[st];
  card.className = "card agent " + info.cls + (a && a.stale ? " stale" : "");
  $("agent-state-text").textContent = info.text;
  $("agent-badge").textContent = info.text;

  let ageSec = null;
  if (a && a.ts) {
    ageSec = Math.max(0, (a.age || 0) + (Date.now() - agentReceivedAt) / 1000);
  }
  $("agent-age").textContent = ageSec == null ? "" : `${fmtAgo(ageSec)}`;

  const showDetail = (st === "tool" || st === "waiting") && a && (a.tool || a.detail);
  $("agent-tool-wrap").classList.toggle("hidden", !showDetail);
  if (showDetail) {
    $("agent-tool").textContent = a.tool || "工具";
    $("agent-detail").textContent = a.detail || "";
    $("agent-detail").title = a.detail || "";
  }

  const showProject = !showDetail && a && a.project && st !== "idle";
  $("agent-project-wrap").classList.toggle("hidden", !showProject);
  if (showProject) {
    $("agent-project").textContent = a.project;
    $("agent-project").title = a.project;
  }

  const installed = !!(a && a.hook_installed);
  $("btn-agent-install").classList.toggle("hidden", installed);
  $("btn-agent-uninstall").classList.toggle("hidden", !installed);

  let foot = "";
  if (agentNotice && Date.now() < agentNoticeUntil) {
    foot = agentNotice;
  } else if (!installed) {
    foot = "未安装 ZCode 钩子：装好后 ZCode 的思考 / 工具 / 授权状态会实时显示在这里";
  } else if (!a || !a.ts) {
    foot = "ZCode 钩子已启用 · 等待 ZCode 会话事件（新开 ZCode 会话后生效）";
  } else if (a.stale) {
    foot = "ZCode 钩子已启用 · 较长时间没有新事件，可能已中断";
  } else if (st === "done") {
    foot = "最近一轮已完成 · ZCode 钩子已启用";
  } else if (st === "idle") {
    foot = "暂无进行中的会话 · ZCode 钩子已启用";
  } else {
    foot = `${a.active || 1} 个活动会话 · ZCode 钩子已启用`;
  }
  $("agent-foot-text").textContent = foot;
  $("agent-foot-text").title = foot;
}

async function refreshAgent() {
  try {
    agentStatus = await invoke("get_agent_status");
    agentReceivedAt = Date.now();
  } catch (e) {
    console.error(e);
  }
  renderAgent();
}

async function onInstallHook() {
  const btn = $("btn-agent-install");
  btn.disabled = true;
  agentNotice = "正在安装钩子…";
  agentNoticeUntil = Date.now() + 8000;
  renderAgent();
  try {
    await invoke("install_agent_hook");
    agentNotice = "钩子已安装，重启 ZCode 后生效";
  } catch (err) {
    agentNotice = String(err);
  }
  agentNoticeUntil = Date.now() + 6000;
  btn.disabled = false;
  await refreshAgent();
}

async function onUninstallHook() {
  const btn = $("btn-agent-uninstall");
  btn.disabled = true;
  try {
    await invoke("uninstall_agent_hook");
    agentNotice = "钩子已卸载";
  } catch (err) {
    agentNotice = String(err);
  }
  agentNoticeUntil = Date.now() + 4000;
  btn.disabled = false;
  await refreshAgent();
}

// ───────────────────────── Cards ─────────────────────────

function render() {
  const ov = currentOverview;
  const cards = $("cards");
  const sug = $("suggestion");

  if (!ov) {
    cards.innerHTML =
      '<div class="card empty">暂无数据，正在首次采集…<br/>可点右上角 ⟳ 立即刷新，或在下方高级配置里填写 API Key。</div>';
    sug.classList.add("hidden");
    $("updated").textContent = "等待首次数据采集…";
    return;
  }

  currentThreshold = ov.alert_threshold_pct || 20;
  $("updated").textContent = `数据更新于 ${fmtTime(ov.updated_at)} · 每 ${pollMinutesLabel} 分钟自动刷新`;

  if (ov.suggestion) {
    sug.textContent = "💡 " + ov.suggestion;
    sug.classList.remove("hidden");
  } else {
    sug.classList.add("hidden");
  }

  const byId = (id) => ov.providers.find((x) => x.id === id || (id === "autoclaw" && x.id === "autoclaw_manual"));
  let html = "";

  // AI 套餐
  html += '<div class="section-title">AI 套餐</div>';
  html += renderPlanCard("glm_zcode", byId("glm_zcode"));

  // DeepSeek
  html += '<div class="section-title">DeepSeek</div>';
  html += renderDeepseekCard(byId("deepseek"));

  // 其他工具
  html += '<div class="section-title">其他工具</div>';
  html += renderCreditsCard("workbuddy", byId("workbuddy"));
  html += renderCreditsCard("autoclaw", byId("autoclaw"));

  cards.innerHTML = html;
  tickCountdowns();
  bindCardActions();
}

function renderPlanCard(id, p) {
  const meta = META[id];
  if (!p) {
    return `<div class="card">
      <div class="card-head"><span class="card-name">${meta.name}<span class="card-sub">${esc(meta.sub)}</span></span><span class="level unknown">未配置</span></div>
      <p class="meta-line">在下方「高级配置 → ZCode」里开启并填入 Coding Plan 套餐 API Key 后自动采集。</p>
    </div>`;
  }
  if (!p.ok) {
    return `<div class="card">
      <div class="card-head"><span class="card-name">${meta.name}<span class="card-sub">${esc(meta.sub)}</span></span><span class="level unknown">无数据</span></div>
      <p class="err-line">${esc(p.error || "请求失败")}</p>
      <div class="actions"><button class="open-link" data-url="${esc(meta.link)}">在官网查看 →</button></div>
    </div>`;
  }

  const planName = p.plan ? String(p.plan).toUpperCase() : "";
  const sub = `${meta.sub}${planName ? " · " + planName + " 套餐" : ""}`;
  const lvl = p.level || "unknown";
  let rows = "";
  for (const w of GLM_WINDOWS) {
    const it = (p.items || []).find((x) => x.label === w.label) || null;
    if (!it) {
      rows += `<div class="quota-row missing">
        <div class="quota-main">
          <div class="quota-title"><span class="quota-label">${w.label}</span><span class="quota-sub">${w.sub}</span></div>
          <span class="quota-pct">--</span>
        </div>
        <div class="bar"><div style="width:0%"></div></div>
        <div class="quota-foot"><span>当前套餐未返回该窗口</span><span class="reset"></span></div>
      </div>`;
      continue;
    }
    const used = it.used_pct != null ? it.used_pct : (it.remaining_pct != null ? 100 - it.remaining_pct : null);
    const full = used != null && used >= 100;
    const warnpct = used != null && used >= 85 && used < 100;
    const width = used != null ? Math.max(0, Math.min(100, used)) : 0;
    // absolute numbers
    let abs = "";
    if (it.total != null) {
      const usedAbs = it.remaining != null ? Math.max(0, it.total - it.remaining) : (used != null ? it.total * used / 100 : null);
      abs = usedAbs != null ? `已用 ${fmtInt(usedAbs, 1)} / ${fmtInt(it.total, 1)}` : `总量 ${fmtInt(it.total, 1)}`;
    } else if (it.remaining != null) {
      abs = `剩余 ${fmtInt(it.remaining, 1)}`;
    } else {
      abs = "按百分比展示";
    }
    let resetText = "";
    if (it.reset_at) {
      resetText = `<span class="reset" data-reset="${it.reset_at}">距重置 ${fmtCountdown(it.reset_at)}（${fmtResetAt(it.reset_at)}）</span>`;
    } else {
      resetText = `<span class="reset">重置时间：${used === 0 || used == null ? "—" : "未返回"}</span>`;
    }
    rows += `<div class="quota-row">
      <div class="quota-main">
        <div class="quota-title"><span class="quota-label">${esc(w.label)}</span><span class="quota-sub">${esc(it.sub || w.sub)}</span></div>
        <span class="quota-pct ${full ? "full" : warnpct ? "warnpct" : ""}">${fmtPct(used)}</span>
      </div>
      <div class="bar ${barClassUsed(used)}"><div style="width:${width}%"></div></div>
      <div class="quota-foot"><span>${abs}</span>${resetText}</div>
    </div>`;
  }

  return `<div class="card">
    <div class="card-head">
      <span class="card-name">${esc(p.name || meta.name)}<span class="card-sub">${esc(sub)} · 官方接口</span></span>
      <span class="level ${esc(lvl)}">${levelText(lvl)}</span>
    </div>
    <div class="quota-list">${rows}</div>
    <div class="actions"><button class="open-link" data-url="${esc(meta.link)}">在官网查看 →</button></div>
  </div>`;
}

function renderDeepseekCard(p) {
  const meta = META.deepseek;
  const wizardBtn = (label, primary) =>
    `<button class="btn-connect ${primary ? "primary" : ""}" data-wizard="${meta.wizardId}">${label}</button>`;

  if (!p) {
    return `<div class="card">
      <div class="card-head"><span class="card-name">${meta.name}<span class="card-sub">${esc(meta.sub)}</span></span><span class="level unknown">未配置</span></div>
      <div class="metrics">
        <div class="metric"><div class="metric-label">今日请求数</div><div class="metric-value na">未连接</div></div>
        <div class="metric"><div class="metric-label">今日 Tokens</div><div class="metric-value na">未连接</div></div>
        <div class="metric"><div class="metric-label">账户余额</div><div class="metric-value na">未配置</div></div>
      </div>
      <p class="meta-line">点「连接账号」在弹窗内登录 platform.deepseek.com，自动捕获今日用量所需的登录态；余额可在高级配置里填 API Key。</p>
      <div class="actions">
        ${wizardBtn("连接账号", true)}
        <button class="open-link" data-url="${esc(meta.link)}">在官网查看 →</button>
      </div>
    </div>`;
  }

  const hasReq = p.today_requests != null;
  const hasTok = p.today_tokens != null;
  const balanceLow = p.balance != null && p.balance < 5;
  const balText = p.balance != null
    ? `<span class="cur">${esc(p.currency || "¥")}</span>${Number(p.balance).toFixed(2)}`
    : `<span class="na">--</span>`;

  let lvl = "unknown", lvlLabel = "无数据";
  if (balanceLow) { lvl = "danger"; lvlLabel = "余额偏低"; }
  else if (p.ok) { lvl = "good"; lvlLabel = hasReq ? "已连接" : "余额正常"; }

  let notice = "";
  if (p.usage_unauthorized) {
    notice = `<p class="err-line">DeepSeek 网页登录态已失效，点下方「重新连接」重新登录平台即可恢复今日用量。</p>`;
  } else if (!hasReq && p.usage_error) {
    notice = `<p class="meta-line">今日用量：${esc(p.usage_error)}（点下方「连接账号」自动抓取平台登录态）</p>`;
  } else if (!hasReq) {
    notice = `<p class="meta-line">今日用量尚未连接：点下方「连接账号」自动抓取 DeepSeek 平台登录态。</p>`;
  }
  if (p.error && p.balance == null) {
    notice += `<p class="err-line">${esc(p.error)}</p>`;
  }

  let extra = [];
  if (p.days_left != null) extra.push(`约可用 ${Math.min(9999, Math.round(p.days_left))} 天`);
  if (p.rate_per_day != null) extra.push(`消耗 ${esc(p.currency || "¥")}${p.rate_per_day.toFixed(2)}/天`);
  if (p.granted_balance != null && p.granted_balance > 0) extra.push(`含赠金 ${fmtBalance(p.granted_balance, p.currency)}`);
  const metaLine = extra.length ? `<p class="meta-line">${extra.join(" · ")}</p>` : "";

  const reconnect = p.usage_unauthorized || !hasReq;
  const btnLabel = p.usage_unauthorized ? "重新连接" : (hasReq ? "重新连接" : "连接账号");

  return `<div class="card">
    <div class="card-head">
      <span class="card-name">${esc(p.name || meta.name)}<span class="card-sub">${esc(meta.sub)}</span></span>
      <span class="level ${lvl}">${lvlLabel}</span>
    </div>
    <div class="metrics">
      <div class="metric"><div class="metric-label">今日请求数</div>
        <div class="metric-value ${hasReq ? "" : "na"}">${hasReq ? `${fmtInt(p.today_requests)}<span class="unit">次</span>` : "未连接"}</div></div>
      <div class="metric"><div class="metric-label">今日 Tokens</div>
        <div class="metric-value ${hasTok ? "" : "na"}" title="${hasTok ? fmtInt(p.today_tokens) : ""}">${hasTok ? fmtInt(p.today_tokens) : "未连接"}</div></div>
      <div class="metric"><div class="metric-label">账户余额${balanceLow ? ' <span style="color:var(--danger)">低于 5 元</span>' : ""}</div>
        <div class="metric-value ${balanceLow ? "low" : ""}" title="${p.balance != null ? fmtBalance(p.balance, p.currency) : ""}">${balText}</div></div>
    </div>
    ${notice}${metaLine}
    <div class="actions">
      ${wizardBtn(btnLabel, reconnect)}
      <button class="open-link" data-url="${esc(meta.link)}">在官网查看 →</button>
    </div>
  </div>`;
}

function renderCreditsCard(id, p) {
  const meta = META[id];
  if (!p) {
    return `<div class="card">
      <div class="card-head"><span class="card-name">${meta.name}<span class="card-sub">${esc(meta.sub)}</span></span><span class="level unknown">未配置</span></div>
      <p class="meta-line">点「连接账号」在弹窗内登录并自动捕获用量接口，不用 F12 / 手抄 Cookie。</p>
      <div class="actions"><button class="btn-connect primary" data-wizard="${meta.wizardId}">连接账号</button></div>
    </div>`;
  }

  let body = "";
  if (p.session_expired) {
    body = `<p class="err-line">登录态已过期，点下方「重新连接」在弹窗内重新登录即可恢复。</p>`;
  } else if (!p.ok) {
    body = `<p class="err-line">${esc(p.error || "请求失败")}</p>`;
  } else if (p.kind === "credits" || p.kind === "manual") {
    const it = (p.items || [])[0];
    if (!it) {
      body = '<p class="meta-line">无额度数据。</p>';
    } else {
      const remPct = it.remaining_pct;
      const used = it.used_pct != null ? it.used_pct : (remPct != null ? 100 - remPct : null);
      const width = remPct != null ? Math.max(0, Math.min(100, remPct)) : null;
      const unit = "积分";
      const remNum = it.remaining != null ? fmtInt(it.remaining, 1) : "--";
      const totalText = it.total != null ? `总量 ${fmtInt(it.total, 1)}` : "";
      const pctText = remPct != null ? `剩余 ${fmtPct(remPct)}` : "";
      body = `<div class="credit-main">
          <div class="credit-value">${remNum}<span class="unit">${unit}</span></div>
          <div class="credit-total">${[pctText, totalText].filter(Boolean).join(" · ")}</div>
        </div>
        ${width != null ? `<div class="bar ${barClassUsed(used)}" style="margin-top:8px"><div style="width:${width}%"></div></div>` : ""}
        <div class="quota-foot" style="margin-top:6px"><span>${esc(it.label || "剩余积分")}</span><span>${used != null ? "已用 " + fmtPct(used) : ""}</span></div>`;
    }
  } else {
    body = '<p class="meta-line">无额度数据。</p>';
  }

  let extra = "";
  if (id === "autoclaw") {
    const rem = p.items && p.items[0] ? p.items[0].remaining : null;
    const tot = p.items && p.items[0] ? p.items[0].total : null;
    const updated = p.source === "manual" ? `（手动 · 更新于 ${fmtTime(p.updated_at)}）` : "";
    extra = `<div class="manual-row">
      <input type="number" id="ac-manual-rem" placeholder="剩余积分" value="${rem ?? ""}" />
      <input type="number" id="ac-manual-total" placeholder="总积分" value="${tot ?? ""}" />
      <button id="btn-ac-save">记录</button>
    </div>
    <p class="meta-line small">${updated}在客户端「设置 → 积分详情」看到数字后手动记一下。</p>`;
  }

  let lvl = p.level || "unknown";
  let lvlText = levelText(lvl);
  if (lvl === "unknown" && p.ok && p.items && p.items.some((i) => i.remaining != null)) {
    lvl = "good";
    lvlText = "已连接";
  }
  const srcTag =
    p.source === "official" ? "官方接口" :
    p.source === "session" ? "已连接 · 自动捕获" :
    p.source === "unofficial" ? "手动接口" : "手动录入";
  const connect = `<button class="btn-connect ${p.source === "session" ? "" : "primary"}" data-wizard="${meta.wizardId}">${p.source === "session" ? "重新连接" : "连接账号"}</button>`;

  return `<div class="card">
    <div class="card-head">
      <span class="card-name">${esc(p.name || meta.name)}<span class="card-sub">${esc(meta.sub)} · ${srcTag}</span></span>
      <span class="level ${esc(lvl)}">${esc(lvlText)}</span>
    </div>
    ${body}${extra}
    <div class="actions">
      ${connect}
      <button class="open-link" data-url="${esc(meta.link)}">在官网查看 →</button>
    </div>
  </div>`;
}

function tickCountdowns() {
  document.querySelectorAll("[data-reset]").forEach((el) => {
    const ms = Number(el.dataset.reset);
    if (!ms) return;
    el.textContent = `距重置 ${fmtCountdown(ms)}（${fmtResetAt(ms)}）`;
  });
}

function bindCardActions() {
  document.querySelectorAll(".open-link").forEach((b) =>
    b.addEventListener("click", () => invoke("open_link", { url: b.dataset.url }))
  );
  document.querySelectorAll("[data-wizard]").forEach((b) =>
    b.addEventListener("click", async () => {
      b.disabled = true;
      const old = b.textContent;
      b.textContent = "正在打开…";
      try {
        await invoke("open_wizard", { providerId: b.dataset.wizard });
      } catch (err) {
        console.error(err);
        b.textContent = "打开失败：" + String(err).slice(0, 30);
        setTimeout(() => (b.textContent = old), 2200);
        b.disabled = false;
        return;
      }
      b.disabled = false;
      b.textContent = old;
    })
  );
  const saveBtn = $("btn-ac-save");
  if (saveBtn) {
    saveBtn.addEventListener("click", async () => {
      const rem = parseFloat($("ac-manual-rem").value);
      const tot = parseFloat($("ac-manual-total").value);
      await invoke("set_manual_value", {
        remaining: isNaN(rem) ? null : rem,
        total: isNaN(tot) ? null : tot,
      });
      saveBtn.textContent = "已记录 ✓";
      setTimeout(() => (saveBtn.textContent = "记录"), 1500);
    });
  }
}

// ───────────────────────── settings ─────────────────────────

let pollMinutesLabel = 10;

async function loadConfigIntoForm() {
  const cfg = await invoke("get_config");
  const path = await invoke("get_config_path");
  $("config-path").textContent = `配置文件：${path}`;
  pollMinutesLabel = cfg.poll_minutes ?? 10;
  $("cfg-poll").value = cfg.poll_minutes ?? 10;
  $("cfg-alert").value = cfg.alert_threshold_pct ?? 20;

  const glm = cfg.glm || {};
  $("cfg-glm-enabled").checked = !!glm.enabled;
  $("cfg-glm-key").value = glm.api_key || "";
  $("cfg-glm-base").value = glm.base || "https://open.bigmodel.cn";

  const ds = cfg.deepseek || {};
  $("cfg-ds-enabled").checked = !!ds.enabled;
  $("cfg-ds-key").value = ds.api_key || "";
  $("cfg-ds-token").value = ds.usage_token || "";

  const wb = cfg.workbuddy || {};
  $("cfg-wb-enabled").checked = !!wb.enabled;
  $("cfg-wb-url").value = wb.url || "https://www.workbuddy.cn/billing/meter/get-user-resource-summary";
  $("cfg-wb-method").value = wb.method || "POST";
  $("cfg-wb-cookie").value = (wb.headers || {})["Cookie"] || "";
  $("cfg-wb-rem").value = wb.remaining_path || "";
  $("cfg-wb-total").value = wb.total_path || "";
  $("cfg-wb-pct").value = wb.remaining_pct_path || "";

  const ac = cfg.autoclaw || {};
  $("cfg-ac-enabled").checked = !!ac.enabled;
  $("cfg-ac-url").value = ac.url || "";
  $("cfg-ac-method").value = ac.method || "POST";
  $("cfg-ac-cookie").value = (ac.headers || {})["Cookie"] || "";
  $("cfg-ac-rem").value = ac.remaining_path || "";
  $("cfg-ac-total").value = ac.total_path || "";
  $("cfg-ac-pct").value = ac.remaining_pct_path || "";
}

/** Update a probe config from the form while preserving captured browser headers. */
function buildProbe(prevProbe, opts) {
  const probe = { ...(prevProbe || {}) };
  const headers = {};
  const prevHeaders = (prevProbe && prevProbe.headers) || {};
  const junk = ["login_url", "capture_mode", "session_profile", "unit_label", "name", "method", "url"];
  for (const k of Object.keys(prevHeaders)) {
    if (junk.includes(k.toLowerCase())) continue;
    const v = prevHeaders[k];
    if (v == null || String(v).startsWith("<")) continue;
    headers[k] = v;
  }
  // drop any existing cookie key (case-insensitive) then set the textarea value
  for (const k of Object.keys(headers)) {
    if (k.toLowerCase() === "cookie") delete headers[k];
  }
  if (opts.cookie) headers["Cookie"] = opts.cookie;
  if (opts.method === "POST" && !Object.keys(headers).some((k) => k.toLowerCase() === "content-type")) {
    headers["Content-Type"] = "application/json";
  }
  probe.enabled = opts.enabled;
  probe.name = opts.name;
  probe.method = opts.method;
  probe.url = opts.url;
  probe.headers = headers;
  probe.remaining_path = opts.rem || null;
  probe.total_path = opts.total || null;
  probe.remaining_pct_path = opts.pct || null;
  probe.unit_label = "积分";
  return probe;
}

async function saveConfigFromForm() {
  const prev = await invoke("get_config");
  const cfg = {
    poll_minutes: parseInt($("cfg-poll").value) || 10,
    alert_threshold_pct: parseFloat($("cfg-alert").value) || 20,
    glm: {
      ...(prev.glm || {}),
      enabled: $("cfg-glm-enabled").checked,
      api_key: $("cfg-glm-key").value.trim(),
      base: $("cfg-glm-base").value,
      auth: (prev.glm && prev.glm.auth) || null,
    },
    deepseek: {
      ...(prev.deepseek || {}),
      enabled: $("cfg-ds-enabled").checked,
      api_key: $("cfg-ds-key").value.trim(),
      usage_token: $("cfg-ds-token").value.trim() || null,
    },
    workbuddy: buildProbe(prev.workbuddy, {
      enabled: $("cfg-wb-enabled").checked,
      name: "WorkBuddy",
      method: $("cfg-wb-method").value,
      url: $("cfg-wb-url").value.trim(),
      cookie: $("cfg-wb-cookie").value.trim(),
      rem: $("cfg-wb-rem").value.trim(),
      total: $("cfg-wb-total").value.trim(),
      pct: $("cfg-wb-pct").value.trim(),
    }),
    autoclaw: buildProbe(prev.autoclaw, {
      enabled: $("cfg-ac-enabled").checked,
      name: "AutoClaw",
      method: $("cfg-ac-method").value,
      url: $("cfg-ac-url").value.trim(),
      cookie: $("cfg-ac-cookie").value.trim(),
      rem: $("cfg-ac-rem").value.trim(),
      total: $("cfg-ac-total").value.trim(),
      pct: $("cfg-ac-pct").value.trim(),
    }),
    autoclaw_manual: prev.autoclaw_manual || { enabled: true },
  };
  await invoke("save_config", { cfg });
  pollMinutesLabel = cfg.poll_minutes;
  const btn = $("btn-save");
  btn.textContent = "已保存，采集中…";
  setTimeout(() => (btn.textContent = "保存并刷新"), 2000);
}

// ───────────────────────── init ─────────────────────────

async function refresh() {
  const btn = $("btn-refresh");
  btn.disabled = true;
  btn.textContent = "…";
  try {
    await invoke("refresh_now");
  } finally {
    btn.disabled = false;
    btn.textContent = "⟳";
  }
}

window.addEventListener("DOMContentLoaded", async () => {
  $("btn-refresh").addEventListener("click", refresh);
  $("btn-settings-toggle").addEventListener("click", () => {
    $("settings-body").classList.toggle("hidden");
    const hidden = $("settings-body").classList.contains("hidden");
    $("settings-toggle-label").textContent = hidden
      ? "⚙ 高级配置（API Key / 手动填 Cookie / DeepSeek 登录态）"
      : "▲ 收起配置";
  });
  $("btn-save").addEventListener("click", saveConfigFromForm);
  $("btn-agent-install").addEventListener("click", onInstallHook);
  $("btn-agent-uninstall").addEventListener("click", onUninstallHook);

  await loadConfigIntoForm();
  await refreshAgent();
  currentOverview = await invoke("get_overview");
  render();
  if (!currentOverview) refresh();

  await listen("overview-updated", (e) => {
    currentOverview = e.payload;
    render();
  });

  await listen("agent-updated", (e) => {
    agentStatus = e.payload;
    agentReceivedAt = Date.now();
    renderAgent();
  });

  await listen("wizard-finished", async (e) => {
    await loadConfigIntoForm();
    await refresh();
    await refreshAgent();
  });

  setInterval(() => {
    tickCountdowns();
    renderAgent();
  }, 1000);
});