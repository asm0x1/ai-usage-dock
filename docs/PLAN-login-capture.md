# 账号连接向导（弹窗登录 + 自动抓包）实施计划

> 目标：WorkBuddy / AutoClaw 两个无官方接口的工具，从"用户自己 F12 抓包抄 Cookie 和字段路径"
> 升级为"应用内弹窗登录 → 自动捕获 → 勾选确认"的向导流程，全程不用打开浏览器 DevTools。

## 一、用户体验流程（以 WorkBuddy 为例）

1. 面板中 WorkBuddy/AutoClaw 卡片新增 **「连接账号」** 按钮
2. 弹出独立向导窗口（内嵌 WebView，加载 workbuddy.cn 登录页）
3. 用户正常登录（扫码/账密，与平时浏览器完全一样）
4. 向导提示"请打开个人中心 → 套餐与用量页面"（或登录后自动导航到已知用量页）
5. 注入脚本拦截所有 fetch/XHR：命中"积分类数值"的 JSON 响应自动进入候选列表
6. 候选列表展示：接口 URL、猜测的字段路径、数值预览 → 用户勾选"这是剩余积分"
7. 确认后写入配置（url + 字段路径 + 会话引用），立即验证一次并进入正常轮询
8. 会话过期时卡片显示"会话过期，点击重新连接"→ 回到第 2 步（会话自动续期失败才触发）

## 二、技术方案

### 2.1 核心组件

| 组件 | 说明 |
|---|---|
| 会话 WebView 窗口 | Tauri 子窗口，每个 provider 独立持久 user-data-dir（Cookie/LocalStorage 落盘，登录一次长期有效） |
| 拦截脚本 | 通过 `initialization_script` 注入（Tauri 注入不受页面 CSP 限制）：monkey-patch `fetch`/`XMLHttpRequest`，把命中的响应结构化后经 invoke 回传 Rust |
| 字段发现器 | Rust 端递归扫描 JSON，对数值字段按关键词（remain/total/balance/credit/point/额度/积分…）+ 数值合理性打分排序 |
| 路径生成器 | 从用户勾选的字段反推 `data.limits[0].remaining` 形式的 JSON 路径 |
| 执行器 | 轮询时复用隐藏会话 WebView 发起请求（会话态自动携带，**彻底免 Cookie 管理**） |

### 2.2 关键决策点（P0 验证）

- **执行器走 WebView 会话**（首选）还是"提取 Cookie + 原生 HTTP"：
  - WebView 方案无需处理 Cookie，但每次轮询要静默拉起隐藏窗口（约 1-2 秒）
  - Cookie 方案复用现有 http_probe，但 HttpOnly Cookie 在 JS 层拿不到，依赖 wry 的 cookies API（跨平台能力待验证）
  - **结论：默认 WebView 会话执行器，原生 HTTP 作为已验证可拿 Cookie 时的优化路径**
- **AutoClaw 登录入口**：需调研其账号体系是否有网页登录域（智谱 SSO），以及积分接口网页可达性；若只能靠桌面客户端 token 流程，则 AutoClaw 保留手动录入，向导只覆盖 WorkBuddy

### 2.4 P0 验证结论（2026-12-29，已通过）

对本机 Tauri 2.13.1 / wry 0.58.2 源码逐项核对，结论如下：

| 验证项 | 结论 |
|---|---|
| 持久会话目录 | `WebviewWindowBuilder::data_directory`（Windows 生效）；macOS WKWebView 不支持该参数，改用 `data_store_identifier`（macOS 14+），失败自动降级共享 profile |
| 注入拦截脚本 | `initialization_script` 在页面脚本前执行，不受站点 CSP 限制；同时 hook `fetch` 与 `XMLHttpRequest`，拦截结果经 Tauri IPC 回传 Rust |
| Cookie 读取 | `WebviewWindow::cookies_for_url` 返回含 HttpOnly/Secure 的完整 Cookie，Windows/macOS 均支持；必须在 `async` 命令中调用以避开 WebView2 死锁 |
| AutoClaw 登录域 | 官方文档确认 AutoClaw 已接入 **Z.AI 统一账号体系**（与 BigModel / ZCode 共用手机号登录），官网 `autoclaw.zhipuai.cn` 可作网页登录入口 → 复用同一套向导 |

**路线优化**：既然可以直接从持久 WebView 读出完整 Cookie（含 HttpOnly），轮询阶段**不必再每次静默拉起隐藏 WebView**——改为把捕获到的 URL / 请求体模板 / 字段路径 / Cookie 写入 `config.json`，继续复用原生 `http_probe` 定时请求。资源占用更低、实现更简单，且 Cookie 过期时点「重新连接」即可刷新。

**窗口形态**：登录窗（直接加载目标站，避免 iframe 被 `X-Frame-Options` 拒绝）＋ 常驻置顶的「连接助手」小窗（展示实时捕获的接口候选与字段勾选），二者协同完成向导。

### 2.3 配置结构变更

```jsonc
// config.json 新增 session 概念（与现有字段并存，旧配置完全兼容）
"workbuddy": {
  "capture_mode": "session",          // session | legacy_cookie
  "url": "...",                        // 捕获到的接口
  "remaining_path": "...", "total_path": "...",
  "session_profile": "workbuddy"       // 持久会话目录名；legacy 模式沿用 headers.Cookie
}
```

## 三、里程碑

| 阶段 | 内容 | 产出/验收 |
|---|---|---|
| **P0 技术验证**（0.5 天）✅ | ① wry/Tauri WebView 持久化 user-data-dir + initialization_script 注入；② fetch/XHR 拦截；③ cookies API 跨平台能力；④ AutoClaw 网页登录域调研 | 见 2.4 验证结论 |
| **P1 向导 MVP**（1-2 天）✅ | 登录窗 + 连接助手浮窗 + 字段打分发现 + 勾选确认 + Cookie 写入配置 + 原生轮询 | `src/session.rs`、`ui/capture.html`、配置结构扩展 |
| **P2 会话健壮性**（0.5 天）✅ | 401/403 → `session_expired` → 卡片「重新连接」；登录页导航辅助；独立 profile 失败降级 | 原「隐藏执行窗口」因改为 Cookie 提取方案而取消 |
| **P3 AutoClaw 接入**（0.5-1 天）✅ | 已确认 Z.AI 统一账号网页登录域，复用同一向导；保留手动录入兜底 | `login_url = https://autoclaw.zhipuai.cn/` |
| **P4 收尾** ✅ | README 更新、cargo check/build 通过、Windows 桌面冒烟验证（登录窗＋连接助手浮窗＋独立 profile）、git 提交 | 已落地 |

## 四、风险与对策

| 风险 | 对策 |
|---|---|
| 目标站改版/字段变化 | 重新点"连接账号"走一遍向导即可（半分钟）；候选确认 UI 本身就是兜底 |
| 登录页有风控/验证码 | 向导内嵌的就是真实网页，与浏览器行为一致，风险低 |
| WebView 会话轮询的资源占用 | 10 分钟一次、捕获完即关窗口；后续可优化为会话 Cookie 提取后原生请求 |
| 各站 cookie 策略差异（SameSite 等） | 会话 WebView 内发起的同源请求天然带上完整凭据，不受影响 |
| 安全 | 会话数据仅存本机 profile 目录；不新增任何外传路径 |

## 五、不做的事（明确边界）

- 不做全自动"无人值守登录"（不碰账号密码代填）
- 不做抓包代理/系统级 MITM（保持应用内嵌方案，避免杀软误报）
- GLM 走官方 Coding Plan Key；DeepSeek 余额走官方 API Key，仅「今日用量」的网页登录态（Bearer Token）复用本向导抓取
## 六、实施补充（2026-12-29 修复鉴权失败）

- **根因**：WorkBuddy 服务端按登录时的浏览器请求头指纹（User-Agent / Origin / Referer）绑定会话；只回放 Cookie 会返回 401 `invalid_token`。reqwest 默认 UA 必然失败。
- **捕获**：注入脚本同时记录 fetch/XHR 请求头（含 `x-client-platform`）、`navigator.userAgent`、`location.href`，相对 URL 绝对化；`fetch` 用访问器属性兜底防止被页面后续覆盖，XHR 覆写 `open/send/setRequestHeader`。
- **跨源上报**：登录窗口加载的是外部站点，Tauri v2 默认拒绝远程页面调用 app 命令（`Command … not allowed by ACL`）。注入脚本改为 `plugin:event|emit` 发 `aidock-capture` 事件，Rust 在 `setup` 里 `listen` 后转给 `session::push_capture`；`capabilities/remote-capture.json` 只对白名单域名 + `wizard-*` 窗口开放 `core:event:default`。
- **保存前复核**：`finish_wizard` 先按捕获到的请求头（页面 JS 头 + UA + Origin + Referer + Accept + Content-Type + Cookie）发原生请求，通过才写 config；失败把服务端 `msg` 拼进提示并保持向导打开。
- **提醒**：`open_wizard` 必须用 `async` 命令，否则在主线程建 WebView2 会死锁；前端 `invoke` 参数名一律 camelCase（`providerId` 等）。