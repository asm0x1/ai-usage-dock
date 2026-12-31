# AI Usage Dock

桌面常驻挂件：实时展示各 AI 工具的用量与剩余额度，帮你决定"现在该用哪个"。

- **macOS**：菜单栏常驻最紧张的一项额度（如 `Z 68%`），点击展开详情面板
- **Windows**：托盘图标 + 右键菜单，单击打开面板；图标按紧张程度显示 绿/黄/红
- 每个工具独立采集，一个挂了不影响其他；面板底部自动给出"建议优先用哪个"
- 剩余低于告警线（默认 20%）时发系统通知
- 关闭面板窗口只是隐藏，程序常驻托盘；从托盘菜单「退出」才真正退出
- **Agent 状态卡**：实时显示 ZCode 会话正在思考 / 执行工具（工具名 + Bash 命令或 Edit 文件名）/ 等待授权 / 思考完成 / 空闲；不在执行时显示所属项目名
- **桌面悬浮缩略窗**：始终置顶的小尺寸无边框卡片（约 320×180），可拖动并记住位置；顶部显示 Agent 状态（状态点 + 状态文字 + 工具/项目细节），下方三行摘要显示 ZCode 滚动/每周/每月额度（口径可切换：剩余数值 / 剩余百分比 / 使用量百分比）、DeepSeek 余额与今日请求/Tokens、WorkBuddy 剩余积分；点击任意用量行或 `⤢` 打开详细面板，`×` 隐藏；托盘菜单「显示 / 隐藏悬浮窗」或主面板右上角「悬浮窗」按钮可随时切换
- 深色/浅色主题自适应，卡片按剩余比例变色，低于告警线（默认 20%）时数字标红

## 支持的工具与数据来源

| 工具 | 数据来源 | 需要的凭据 | 说明 |
|---|---|---|---|
| ZCode（GLM Coding Plan） | 事实标准监控接口 `/api/monitor/usage/quota/limit` | Coding Plan API Key | 滚动（5 小时窗口）/ 每周 / 每月三档额度，支持切换**剩余数值 / 剩余百分比 / 使用量百分比** + 距重置倒计时；套餐未返回的窗口不展示 |
| DeepSeek | 官方接口 `/user/balance` + 平台用量接口 | API Key + 平台网页登录态 | 账户余额（低于 5 元变红）；今日请求数 / 今日 Tokens 需在向导里登录 platform.deepseek.com 抓取 Bearer Token |
| WorkBuddy | 应用内弹窗登录 + 自动捕获 | 网页登录一次（自动提取登录态与请求头指纹） | 无需 F12 抓包；会话过期时点「重新连接」 |

> 凭据只存本机：`~/.config/ai-usage-dock/config.json`（Windows 在 `%APPDATA%\ai-usage-dock\config.json`），不会上传到任何服务器。

## 快速开始（开发者本机构建）

需要：Rust 1.77+、（Windows）VS Build Tools C++ 工作负载。前端为纯静态文件，日常 `cargo` 构建无需 Node；打安装包用仓库自带的 `@tauri-apps/cli`（`npm ci`）。

### 方式一：GitHub Actions 云端构建并部署（推荐，本机零安装）
不想在每台电脑上装 Rust / VS Build Tools？项目自带 `.github/workflows/build.yml`，推送到 GitHub 后自动构建 Windows 产物：

- Windows → NSIS 安装包（`AI Usage Dock_x.y.z_x64-setup.exe`）+ 独立 exe

步骤：

1. GitHub 上新建一个仓库（私有即可；**公开仓库 Actions 完全免费**）
2. 推送代码：

   ```bash
   cd ai-usage-dock
   git remote add origin https://github.com/<你的用户名>/ai-usage-dock.git
   git push -u origin main
   ```

3. 打开仓库的 **Actions** 页面 → 等构建跑完（首次约 10-15 分钟，之后有缓存会快很多）→ 在这次运行的 **Artifacts** 里下载 `ai-usage-dock-windows`（含安装包与 exe）
4. 打 tag 即为"部署到 Release"：`git tag v0.1.0 && git push origin v0.1.0`，工作流会把安装包和 exe 自动挂到该 tag 的 GitHub Release 上

以后改了代码 `git push` 即可自动重新构建，任何电脑上都不需要装构建环境。

### 方式二：本机构建

```bash
cd ai-usage-dock/src-tauri
cargo run            # 开发模式直接跑
cargo build --release
```

打安装包（可选）：

```bash
npm ci
npm run tauri build -- --bundles nsis   # 产物：src-tauri/target/release/bundle/nsis/*-setup.exe
```

两台电脑（Mac / Windows）各构建一次即可，配置文件各自独立。macOS 打包需另备 `icon.icns` 并把 `bundle.targets` 换成 `dmg`/`app`，当前工作流只覆盖 Windows。

## 配置指引

ZCode / DeepSeek 在面板「高级配置」里填官方 API Key / 平台登录态；WorkBuddy 推荐走**弹窗登录向导**。所有凭据只写入本机 config.json，也可直接编辑。

### ZCode（GLM Coding Plan）

1. 打开 [bigmodel.cn 控制台](https://bigmodel.cn/) → 个人编程套餐，创建 **Coding Plan API Key**（套餐 Key，不是普通 API Key）
2. 面板配置里勾选启用、粘贴 Key。国际站账号把站点切到 `api.z.ai`
3. **显示口径可切换**：在「高级配置 → ZCode → 显示口径」下拉选择（或直接改 config.json 的 `glm.display_mode`），三种口径在详情面板、桌面悬浮窗、托盘图标与菜单同步生效：
   - `remaining_value` **剩余数值**（默认，如 `258 / 2,000`）
   - `remaining_pct` **剩余百分比**（如 `12.9%`）
   - `used_pct` **使用量百分比**（最早版本样式，如 `87%`，进度条按已用填充）
   保存后立即生效，无需重启

### DeepSeek

1. [platform.deepseek.com](https://platform.deepseek.com/) → API Keys 创建 Key
2. 勾选启用、粘贴 Key。余额立即生效；消耗速率与"约可用天数"会在积累 1 天数据后出现
3. 今日请求数 / 今日 Tokens：在面板 DeepSeek 卡片点 **「连接账号」**，在弹出的 `platform.deepseek.com` 窗口里登录（扫码/账号密码），助手捕获到 `Authorization: Bearer …` 后点「完成连接」。登录态失效时卡片会提示「网页登录态已失效，请重新连接」

### Agent 状态卡（ZCode 钩子）

1. 面板顶部 Agent 卡点击 **「安装 ZCode 钩子」**（写入 `~/.zcode/cli/config.json`，会先备份原配置；也可随时「卸载钩子」还原）
2. 钩子脚本 `aidock-zcode-hook.py` 在 ZCode 会话事件（UserPromptSubmit / PreToolUse / PostToolUse / PostToolUseFailure / PermissionRequest / Stop）发生时，通过本机 UDP `127.0.0.1:18788` 上报给挂件
3. 状态映射：思考中 → `thinking`；工具执行 → `tool`（显示工具名与 Bash 命令 / Edit 文件名）；等待授权 → `waiting`；一轮结束 → `done`；无会话 → `idle`。空闲时显示最近会话所属项目名
4. 钩子需要本机 Python 3（优先使用 `%LOCALAPPDATA%\Programs\Python\Python*`、`C:\Python*` 等稳定安装路径）

### WorkBuddy（弹窗登录自动捕获，推荐）

不用打开 F12、不用手抄 Cookie：

1. 在面板对应卡片点 **「连接账号」**
2. 弹出两个窗口：左边是目标网站登录页（正常扫码 / 验证码登录），右边是常驻置顶的「连接助手」
3. 登录后在左侧窗口打开 **「个人中心 → 套餐 / 用量 / 积分」** 页面（或点右侧「打开用量页」）
4. 右侧会自动列出拦截到的接口和识别出的数值字段，勾选标着「剩余」的那一项，再点 **「完成连接」**
5. 应用从持久会话直接读取完整登录态（含 HttpOnly Cookie）写入本机配置，立即开始自动轮询

会话过期（401/403）时卡片会提示「登录态已过期」，点 **「重新连接」** 重走一遍即可；网站改版或字段变化也同样重新连接一次。详细设计与技术说明见 [docs/PLAN-login-capture.md](docs/PLAN-login-capture.md)。

> **为什么之前会提示「鉴权失败」？** WorkBuddy 服务端把登录态绑定在登录时的浏览器请求头指纹上（User-Agent / Origin / Referer）。只回放 Cookie 会被判 401 `invalid_token`。现在注入脚本会同时捕获页面 `fetch`/XHR 的请求头、UA 与页面地址，向导点「完成连接」时**先用原生请求复核通过才保存**，调用失败会直接给出服务端原因并保持向导打开。

**手动兜底**：展开「高级配置」仍可手动填写接口地址、Cookie 和字段路径（如 `data.TotalCredits`）。

## 项目结构

```
ai-usage-dock/
├── src-tauri/
│   ├── src/
│   │   ├── main.rs          # 入口：命令、轮询循环、窗口/托盘事件
│   │   ├── config.rs        # 配置读写
│   │   ├── history.rs       # 数据类型 + 本地历史缓存（消耗速率来源）
│   │   ├── font.rs          # 内嵌 5x7 点阵字体（托盘数字图标渲染）
│   │   ├── tray.rs          # 托盘图标与菜单
│   │   ├── mini.rs          # 始终置顶的桌面悬浮缩略窗（创建、位置记忆、显隐切换）
│   │   ├── session.rs       # 弹窗登录向导：注入拦截、字段发现、请求头/Cookie 提取与复核
│   │   ├── agent.rs         # Agent 状态机 + UDP 上报监听 + ZCode 钩子安装/卸载
│   │   ├── hooks/aidock-zcode-hook.py  # 内嵌到二进制的 ZCode 钩子脚本
│   │   └── providers/       # glm.rs / deepseek.rs / http_probe.rs + 归一化
│   ├── capabilities/        # default.json（本地窗口）/ remote-capture.json（登录向导页面事件上报）
│   ├── tauri.conf.json
│   └── icons/
├── ui/                      # 面板 + 悬浮缩略窗 + 连接助手（纯静态 HTML/CSS/JS）
│   ├── index.html / app.js / style.css
│   ├── mini.html / mini.js / mini.css  # 桌面悬浮缩略窗（始终置顶）
│   └── capture.html         # 登录捕获候选确认浮窗
├── docs/PLAN-login-capture.md
└── tools/gen-icon.cjs       # 图标生成脚本
```

## 开机自启

- **macOS**：系统设置 → 通用 → 登录项，把 .app 加入
- **Windows**：`Win+R` → `shell:startup`，放入 release exe 的快捷方式

## 已知限制

- GLM 团队版套餐 Key 需要额外的组织/项目请求头，暂不支持
- GLM 部分套餐（如 LITE）只返回滚动/每周两档窗口、没有每月额度；未返回的窗口（如「每月剩余」）会直接隐藏，只展示套餐实际返回的窗口
- WorkBuddy 非官方接口不保证长期有效，失效时工具会明确提示而不是瞎猜
- AutoClaw 已在界面中移除（官方无可用接口、手录需先打开客户端查看，价值不大）
- DeepSeek 今日请求数/Tokens 依赖 platform.deepseek.com 网页登录态（未登录时显示「未连接」，余额不受影响）
- 深度用量明细（按任务/模型）仍需到各平台官网导出，本工具只做"剩余额度"监控
