const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const META = {
  glm_zcode: {
    name: "ZCode",
    sub: "GLM Coding Plan",
    link: "https://bigmodel.cn/coding-plan/personal/usage",
  },
  deepseek: {
    name: "DeepSeek Harness",
    sub: "DeepSeek API",
    link: "https://platform.deepseek.com/usage",
  },
  workbuddy: {
    name: "WorkBuddy",
    sub: "腾讯 · 弹窗登录自动捕获",
    link: "https://www.workbuddy.cn/",
    wizard: true,
  },
  autoclaw: {
    name: "AutoClaw",
    sub: "智谱 · Z.AI 账号自动捕获",
    link: "https://autoclaw.zhipuai.cn/",
    wizard: true,
  },
};
const ORDER = ["glm_zcode", "deepseek", "workbuddy", "autoclaw"];

function $(id) {
  return document.getElementById(id);
}
function esc(s) {
  return String(s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );
}
function fmtTime(ms) {
  if (!ms) return "--";
  const d = new Date(ms);
  const p = (n) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}`;
}
function fmtCountdown(ms) {
  const diff = Math.max(0, ms - Date.now()) / 1000;
  if (diff >= 86400) return `${Math.round(diff / 86400)} 天后重置`;
  if (diff >= 3600) return `${Math.round(diff / 3600)} 小时后重置`;
  if (diff >= 60) return `${Math.round(diff / 60)} 分钟后重置`;
  return "即将重置";
}
function fmtNum(v) {
  if (v == null) return "--";
  if (v >= 100000) return `${(v / 10000).toFixed(1)}万`;
  if (v >= 100) return Math.round(v).toString();
  return Math.round(v * 10) / 10;
}
function fmtBalance(v, cur) {
  if (v == null) return "--";
  return `${cur || ""}${Math.round(v * 100) / 100}`;
}

function levelClass(pct) {
  if (pct == null) return "unknown";
  const thr = currentThreshold;
  if (pct < thr) return "danger";
  if (pct < 50) return "warn";
  return "good";
}

let currentOverview = null;
let currentThreshold = 20;

function render() {
  const ov = currentOverview;
  const cards = $("cards");
  const sug = $("suggestion");

  if (!ov) {
    cards.innerHTML =
      '<div class="empty">暂无数据。<br/>点击下方卡片「连接账号」弹窗登录自动捕获，或在高级配置里填 API Key。</div>';
    sug.classList.add("hidden");
    $("updated").textContent = "等待首次数据采集…";
    return;
  }

  currentThreshold = ov.alert_threshold_pct || 20;
  $("updated").textContent = `数据更新于 ${fmtTime(ov.updated_at)}`;

  if (ov.suggestion) {
    sug.textContent = ov.suggestion;
    sug.classList.remove("hidden");
  } else {
    sug.classList.add("hidden");
  }

  let html = "";
  for (const id of ORDER) {
    const p = ov.providers.find(
      (x) => x.id === id || (id === "autoclaw" && x.id === "autoclaw_manual")
    );
    html += renderCard(id, p);
  }
  cards.innerHTML = html;
  bindCardActions();
}

function renderCard(id, p) {
  const meta = META[id];
  if (!p) {
    return `<div class="card">
      <div class="card-head"><span class="card-name">${meta.name}<span class="card-sub">${esc(meta.sub)}</span></span><span class="level unknown">未配置</span></div>
      ${meta.wizard
        ? `<p class="meta-line">点「连接账号」在弹窗内登录并自动捕获用量接口，不用 F12 / 手抄 Cookie。</p>
           <div class="actions"><button class="btn-connect primary" data-wizard="${id}">连接账号</button></div>`
        : `<p class="meta-line">在下方「高级配置」里开启并填入 API Key 后自动采集。</p>`}
    </div>`;
  }

  let body = "";
  if (p.session_expired) {
    body = `<p class="err-line">登录态已过期，点下方「重新连接」在弹窗内重新登录即可恢复。</p>`;
  } else if (!p.ok) {
    body = `<p class="err-line">${esc(p.error || "请求失败")}</p>`;
  } else if (p.kind === "balance") {
    const cur = p.currency || "¥";
    const rate = p.rate_per_day != null ? `${cur}${p.rate_per_day.toFixed(2)}/天` : null;
    const days = p.days_left != null ? `约可用 ${Math.min(9999, Math.round(p.days_left))} 天` : null;
    const granted =
      p.granted_balance != null && p.granted_balance > 0
        ? `（含赠金 ${fmtBalance(p.granted_balance, cur)}）`
        : "";
    body = `<div class="item">
      <div class="ok-line"><span class="big">${fmtBalance(p.balance, cur)}</span> 可用 ${granted}</div>
      <p class="meta-line">${[rate, days].filter(Boolean).join(" · ") || "积累几天数据后可估算消耗速率"}</p>
    </div>`;
  } else {
    for (const it of p.items) {
      const pct = it.remaining_pct;
      const lvl = levelClass(pct);
      const reset = it.reset_at ? ` · ${fmtCountdown(it.reset_at)}` : "";
      const abs =
        it.remaining != null
          ? ` 剩 ${fmtNum(it.remaining)}${it.total != null ? ` / ${fmtNum(it.total)}` : ""}`
          : "";
      body += `<div class="item">
        <div class="item-label"><span>${esc(it.label)}${reset}</span><span class="val">${pct != null ? Math.round(pct) + "%" : "--"}</span></div>
        <div class="bar ${lvl}"><div style="width:${pct != null ? Math.max(2, Math.min(100, pct)) : 0}%"></div></div>
        <p class="meta-line">${abs || "无绝对值数据，按百分比展示"}</p>
      </div>`;
    }
    if (!p.items.length) body = '<p class="meta-line">无额度数据。</p>';
  }

  let extra = "";
  if (id === "autoclaw") {
    const rem = p.items[0]?.remaining;
    const tot = p.items[0]?.total;
    const updated = p.source === "manual" ? `（手动 · 更新于 ${fmtTime(p.updated_at)}）` : "";
    extra = `<div class="manual-row">
      <input type="number" id="ac-manual-rem" placeholder="剩余积分" value="${rem ?? ""}" />
      <input type="number" id="ac-manual-total" placeholder="总积分" value="${tot ?? ""}" />
      <button id="btn-ac-save">记录</button>
    </div>
    <p class="meta-line small">${updated}在客户端「设置 → 积分详情」看到数字后手动记一下。</p>`;
  }

  const lvl = p.level || "unknown";
  const lvlText =
    lvl === "good" ? "充足" : lvl === "warn" ? "偏低" : lvl === "danger" ? "紧张" : "无数据";
  const srcTag =
    p.source === "official" ? "官方接口" :
    p.source === "session" ? "已连接 · 自动捕获" :
    p.source === "unofficial" ? "手动接口" : "手动录入";
  const connect = meta.wizard
    ? `<button class="btn-connect ${p.source === "session" ? "" : "primary"}" data-wizard="${id}">${p.source === "session" ? "重新连接" : "连接账号"}</button>`
    : "";
  const actions = `<div class="actions">
    ${connect}
    <button class="open-link" data-url="${esc(meta.link)}">在官网查看 →</button>
  </div>`;

  return `<div class="card">
    <div class="card-head">
      <span class="card-name">${esc(p.name)}<span class="card-sub">${esc(meta.sub)} · ${srcTag}</span></span>
      <span class="level ${lvl}">${lvlText}</span>
    </div>
    ${body}${extra}${actions}
  </div>`;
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
        await invoke("open_wizard", { provider_id: b.dataset.wizard });
      } catch (err) {
        console.error(err);
        b.textContent = "打开失败";
        setTimeout(() => (b.textContent = old), 1800);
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

// ---------- settings ----------

async function loadConfigIntoForm() {
  const cfg = await invoke("get_config");
  const path = await invoke("get_config_path");
  $("config-path").textContent = `配置文件：${path}`;
  $("cfg-poll").value = cfg.poll_minutes ?? 10;
  $("cfg-alert").value = cfg.alert_threshold_pct ?? 20;

  const glm = cfg.glm || {};
  $("cfg-glm-enabled").checked = !!glm.enabled;
  $("cfg-glm-key").value = glm.api_key || "";
  $("cfg-glm-base").value = glm.base || "https://open.bigmodel.cn";

  const ds = cfg.deepseek || {};
  $("cfg-ds-enabled").checked = !!ds.enabled;
  $("cfg-ds-key").value = ds.api_key || "";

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

async function saveConfigFromForm() {
  const prev = await invoke("get_config");
  const wbHeaders = { "Content-Type": "application/json" };
  if ($("cfg-wb-cookie").value.trim()) wbHeaders["Cookie"] = $("cfg-wb-cookie").value.trim();
  const acHeaders = {};
  if ($("cfg-ac-cookie").value.trim()) acHeaders["Cookie"] = $("cfg-ac-cookie").value.trim();

  const cfg = {
    poll_minutes: parseInt($("cfg-poll").value) || 10,
    alert_threshold_pct: parseFloat($("cfg-alert").value) || 20,
    glm: {
      enabled: $("cfg-glm-enabled").checked,
      api_key: $("cfg-glm-key").value.trim(),
      base: $("cfg-glm-base").value,
      auth: null,
    },
    deepseek: {
      enabled: $("cfg-ds-enabled").checked,
      api_key: $("cfg-ds-key").value.trim(),
    },
    workbuddy: {
      ...(prev.workbuddy || {}),
      enabled: $("cfg-wb-enabled").checked,
      name: "WorkBuddy",
      method: $("cfg-wb-method").value,
      url: $("cfg-wb-url").value.trim(),
      headers: wbHeaders,
      remaining_path: $("cfg-wb-rem").value.trim() || null,
      total_path: $("cfg-wb-total").value.trim() || null,
      remaining_pct_path: $("cfg-wb-pct").value.trim() || null,
      unit_label: "积分",
    },
    autoclaw: {
      ...(prev.autoclaw || {}),
      enabled: $("cfg-ac-enabled").checked,
      name: "AutoClaw",
      method: $("cfg-ac-method").value,
      url: $("cfg-ac-url").value.trim(),
      headers: acHeaders,
      remaining_path: $("cfg-ac-rem").value.trim() || null,
      total_path: $("cfg-ac-total").value.trim() || null,
      remaining_pct_path: $("cfg-ac-pct").value.trim() || null,
      unit_label: "积分",
    },
    autoclaw_manual: prev.autoclaw_manual || { enabled: true },
  };
  await invoke("save_config", { cfg });
  const btn = $("btn-save");
  btn.textContent = "已保存，采集中…";
  setTimeout(() => (btn.textContent = "保存并刷新"), 2000);
}

// ---------- init ----------

async function refresh() {
  const btn = $("btn-refresh");
  btn.disabled = true;
  btn.textContent = "刷新中…";
  try {
    await invoke("refresh_now");
  } finally {
    btn.disabled = false;
    btn.textContent = "刷新";
  }
}

window.addEventListener("DOMContentLoaded", async () => {
  $("btn-refresh").addEventListener("click", refresh);
  $("btn-settings-toggle").addEventListener("click", () => {
    $("settings-body").classList.toggle("hidden");
    const hidden = $("settings-body").classList.contains("hidden");
    $("settings-toggle-label").textContent = hidden
      ? "⚙ 高级配置（API Key / 手动填 Cookie）"
      : "▲ 收起配置";
  });
  $("btn-save").addEventListener("click", saveConfigFromForm);

  await loadConfigIntoForm();
  currentOverview = await invoke("get_overview");
  render();
  if (!currentOverview) refresh();

  await listen("overview-updated", (e) => {
    currentOverview = e.payload;
    render();
  });

  await listen("wizard-finished", async () => {
    await loadConfigIntoForm();
    await refresh();
  });
});
