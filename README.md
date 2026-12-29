# AI Usage Dock

桌面常驻挂件：实时展示各 AI 工具的用量与剩余额度，帮你决定"现在该用哪个"。

- **macOS**：菜单栏常驻最紧张的一项额度（如 `Z 68%`），点击展开详情面板
- **Windows**：托盘图标 + 右键菜单，单击打开面板；图标按紧张程度显示 绿/黄/红
- 每个工具独立采集，一个挂了不影响其他；面板底部自动给出"建议优先用哪个"
- 剩余低于告警线（默认 20%）时发系统通知
- 关闭面板窗口只是隐藏，程序常驻托盘；从托盘菜单「退出」才真正退出

## 支持的工具与数据来源

| 工具 | 数据来源 | 需要的凭据 | 说明 |
|---|---|---|---|
| ZCode（GLM Coding Plan） | 事实标准监控接口 `/api/monitor/usage/quota/limit` | Coding Plan API Key | 5 小时窗口 + 每周窗口 + 工具月额度、重置时间全自动 |
| DeepSeek | 官方接口 `/user/balance` | API Key | 余额全自动；消耗速率由本地历史差分算出 |
| WorkBuddy | 非官方接口（社区逆向） | 网页登录 Cookie | 接口或 Cookie 失效时面板会提示，届时需重新粘贴 Cookie |
| AutoClaw | 无公开接口 | 手动录入 / 抓包接口（可选） | 卡片内直接记数字；也可抓包后配置自动查 |

> 凭据只存本机：`~/.config/ai-usage-dock/config.json`（Windows 在 `%APPDATA%\ai-usage-dock\config.json`），不会上传到任何服务器。

## 快速开始（开发者本机构建）

需要：Rust 1.77+、（Windows）VS Build Tools C++ 工作负载、（macOS）Xcode Command Line Tools。前端为纯静态文件，无需 Node。

### 方式一：GitHub Actions 云端构建（推荐，本机零安装）

不想在每台电脑上装 Rust / VS Build Tools / Xcode CLT？项目自带 `.github/workflows/build.yml`，推送到 GitHub 后自动构建三份产物：

- macOS Apple Silicon（M 系列芯片）→ `.dmg` / `.app`
- macOS Intel → `.dmg` / `.app`
- Windows → NSIS 安装包 + 独立 exe

步骤：

1. GitHub 上新建一个仓库（私有即可；**公开仓库 Actions 完全免费**，私有仓库 macOS 构建消耗免费额度较快）
2. 推送代码：

   ```bash
   cd ai-usage-dock
   git remote add origin https://github.com/<你的用户名>/ai-usage-dock.git
   git push -u origin main
   ```

3. 打开仓库的 **Actions** 页面 → 等构建跑完（首次约 10-15 分钟，之后有缓存会快很多）→ 在这次运行的 **Artifacts** 里下载对应平台的安装包

以后改了代码 `git push` 即可自动重新构建，任何电脑上都不需要装构建环境。

### 方式二：本机构建

```bash
cd ai-usage-dock/src-tauri
cargo run            # 开发模式直接跑
cargo build --release
```

打安装包（可选，需要 tauri CLI）：

```bash
npm i -g @tauri-apps/cli
npx tauri build      # Windows 出 NSIS 安装包；macOS 出 .app/.dmg
```

两台电脑（Mac / Windows）各构建一次即可，配置文件各自独立。

## 配置指引

面板里点「配置」可直接填写并保存（推荐），也可直接编辑 config.json。

### ZCode（GLM Coding Plan）

1. 打开 [bigmodel.cn 控制台](https://bigmodel.cn/) → 个人编程套餐，创建 **Coding Plan API Key**（套餐 Key，不是普通 API Key）
2. 面板配置里勾选启用、粘贴 Key。国际站账号把站点切到 `api.z.ai`

### DeepSeek

1. [platform.deepseek.com](https://platform.deepseek.com/) → API Keys 创建 Key
2. 勾选启用、粘贴 Key。余额立即生效；消耗速率与"约可用天数"会在积累 1 天数据后出现

### WorkBuddy（非官方接口）

1. 浏览器登录 workbuddy.cn，按 F12 打开 DevTools → Network
2. 在「个人中心 → 套餐与用量」页面里刷新，找返回积分数字的请求（如 `get-user-resource-summary`）
3. 把 **请求地址**、**整段 Cookie** 抄到配置里；展开响应 JSON，找到"剩余积分/总积分"对应的字段路径，填成如 `data.remaining`、`data.total` 的形式（支持 `data.limits[0].remaining` 写法）
4. Cookie 过期后接口会报 401/403，重新复制粘贴即可

### AutoClaw

- **手动**（默认）：在 AutoClaw 客户端「设置 → 积分详情」看到剩余积分后，在面板卡片里输入并点「记录」
- **自动（可选）**：AutoClaw 客户端内置网页，可用系统代理抓包工具（Charles/mitmproxy）找到积分接口后，像 WorkBuddy 一样填入配置。接口随时可能变更，失效就回退手动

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
│   │   └── providers/       # glm.rs / deepseek.rs / http_probe.rs + 归一化
│   ├── tauri.conf.json
│   └── icons/
├── ui/                      # 面板（纯静态 HTML/CSS/JS）
└── tools/gen-icon.cjs       # 图标生成脚本
```

## 开机自启

- **macOS**：系统设置 → 通用 → 登录项，把 .app 加入
- **Windows**：`Win+R` → `shell:startup`，放入 release exe 的快捷方式

## 已知限制

- GLM 团队版套餐 Key 需要额外的组织/项目请求头，暂不支持
- WorkBuddy/AutoClaw 非官方接口不保证长期有效，失效时工具会明确提示而不是瞎猜
- 深度用量明细（按任务/模型）仍需到各平台官网导出，本工具只做"剩余额度"监控
