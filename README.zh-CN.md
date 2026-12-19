# DSH Stack

[English](./README.md) | **简体中文**

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20%7C%201.88%2B-orange.svg)](https://www.rust-lang.org/)
[![Dioxus](https://img.shields.io/badge/Dioxus-0.7-0f766e.svg)](https://dioxuslabs.com/)
[![Node.js](https://img.shields.io/badge/Node.js-24%2B-339933.svg)](https://nodejs.org/)

面向 [DeepSeek Harness (`dsh`)](https://github.com/deepseek-ai/deepseek-harness) 的**自托管无前端（Headless）API Server** 与**全平台 Rust 轻量客户端**（**macOS 桌面端**、**同源 Web PWA**、**iOS**、**Android** 与 **纯终端 CLI / TUI**）。

> 用「24×7 Docker 云端 Linux 工作站 + 基于 **Dioxus 0.7** 与 [**dioxus-shadcn**](https://github.com/dioxuspress/dioxus-ui) 的多端原生客户端」替代笨重的 Electron + React 桌面外壳——全端共享纯 Rust 线协议库 `dsh-client-rs`，零 Electron、零 `eval`、100% 中英双语一致。

---

## 系统架构

```mermaid
flowchart LR
  subgraph Clients["全平台 Rust 客户端 (dsh-stack/client)"]
    Desktop["DSH Desktop\n(macOS .app / .dmg)"]
    PWA["同源 Web PWA\n(WASM + Service Worker)"]
    Mobile["iOS & Android\n(Dioxus Mobile)"]
    TUI["dsh-tui\n(CLI & ratatui TUI)"]
  end

  Proxy["TLS 反向代理\n(Caddy / Nginx / Pingora)\n或 SSH 隧道"]

  subgraph Server["Headless DSH API Server (Linux Docker)"]
    Auth["static-token-auth\n(多设备 SHA-256 + HttpOnly Cookie)"]
    Gateway["Typert HTTP /api/*\n+ WS /api/remote.mux"]
    Core["DSH Cordis Host 核心\n(Agent Loop / 沙箱 / Session v4 / MCP / Skills)"]
    Workstation["云端工作站\n(Rust/TS/Python 工具链 / Host LSP / 无头 Chromium)"]
    Relay["notification-relay\n(飞书 / Telegram / Bark / HMAC + RFC 8291 Web Push)"]
    Bridge["session-handoff & desktop-bridge\n(60s 一次性扫码配对 + 出站 WSS /rc 远程桥接)"]
  end

  Desktop -->|Bearer + WSS| Proxy
  Desktop -.->|出站 WSS /api/bridge/agent| Proxy
  PWA -->|同源 Cookie + WSS| Proxy
  Mobile -->|Bearer + WSS + /api/bridge/mux| Proxy
  TUI -->|Bearer + WSS| Proxy
  Proxy --> Auth --> Gateway --> Core
  Core --- Workstation
  Core --> Relay
  Gateway --- Bridge
```

---

## 全端支持矩阵

| 目标端 | 产物 / 入口 | 核心能力 |
| :--- | :--- | :--- |
| **无前端服务端** | `server/Dockerfile` + `docker-compose.yml` | 剥离 60+ 浏览器 UI 插件的纯 Host 运行时、Linux `bubblewrap` + `Landlock` 沙箱、Rust/TS/Python 工具链 + Host LSP（`DSH_ENABLE_LSP=1`）、持久化 Zsh + Starship（`INSTALL_ZSH_STARSHIP=1`、`sync-shell-config.sh`）、按需 Playwright 无头浏览器（`DSH_ENABLE_BROWSER=1`）、按需 Forge PR/MR 纯 Host 栈（`DSH_ENABLE_FORGE=1`，内置 `gh` + `glab` + 企业自签 CA 合并）、只读 `/api/git/*`、按需飞书/Lark 与 QQ 双向 IM 机器人 Host（`DSH_ENABLE_IM=1`，`imConnector/*`）、按需纯 Host 实验能力套件（`DSH_ENABLE_EXPERIMENTAL=1`）与 SSH 远程执行主机（`DSH_ENABLE_EXEC_HOST=1`）、内置 `session-handoff`（60s 单次扫码配对与零扫码会话接力）与 `desktop-bridge`（`DSH_ENABLE_BRIDGE=1` 出站 WSS Mac 远程操控中继）、在线 SQLite 备份与版本回滚 |
| **macOS 桌面端** | `DSH Desktop.app` 与 `.dmg` | 透明一体化标题栏、双语 AppKit 原生菜单栏与系统托盘、关窗驻留托盘、Dock 角标与弹跳提醒、可选 macOS Keychain（`dev.dshstack.desktop`）、可拖拽三栏工作台、`⌘K` 全局命令面板、Local-First 本地项目浏览/轻量编辑/Git/本机 `gh`&`glab` PR 审查、全局保活本机 PTY（`zsh`/Starship）与底部快捷终端抽屉（`⌃\``）、CoreText Nerd Font 与 iTerm2/Terminal 配色字体同步、可选 `127.0.0.1` 本机 Agent 节点、`/handoff` 推送会话到手机与 `/rc` 出站远程操控桥接（支持 `caffeinate -i` 防休眠） |
| **Web (WASM) PWA** | 由 `dsh-server` 同源托管 | 设备绑定 `HttpOnly; SameSite=Strict; Secure` 会话 Cookie、可安装全屏 PWA（`manifest.webmanifest` + `sw.js`）、零 `eval` `web-sys` `PushManager` 标准后台 Web Push、在线桌面桥接节点一键接管 |
| **iOS** | Simulator（`run-ios-sim.sh`）与真机（`run-ios-device.sh`） | 适配新版 iOS SDK 的 `DshSceneDelegate` 桥接（支持 `dsh://` 深链与防拼音 IME 干扰表单）、移动端瘦身 5 Tab 导航（`会话 \| 文件 \| 任务 \| 节点 \| 设置`，隐藏 Docker 交互终端并整合定时/后台任务）、零扫码 `/handoff` 顶栏接管与 60s 一次性配对码、一键远程接管 Mac 桌面会话、切回前台快连、`xcrun devicectl` 真机签名安装 |
| **Android** | Arm64 Release APK（`build-android.sh`） | 纯命令行工具链（`cmdline-tools` + NDK 27 + Temurin JDK 17，免装 Android Studio）、统一包名 `dev.dshstack.desktop`、支持 `--install` 直接 `adb` 装机 |
| **终端 CLI / TUI** | `dsh-tui` | 复用 `~/.config/dsh-client/hosts.json` 与 Keychain；支持无头子命令（`health`、`sessions`、`search`、`ask`、`export`）及全屏交互式 `ratatui` TUI（含工具审批弹窗） |

---

## 核心特性

- **官方桌面端完整功能迁移（零 Electron）**：
  - 多工作区与多会话管理、SQLite FTS5 跨会话全文搜索、置顶/归档/分叉（Fork）、回合大纲与整会话统计抽屉、Markdown / ZIP 导出、消息回退（Rewind）、右侧支线对话（Sidechat）、消息与代码块一键引用回复（Quote）、重启/崩溃会话恢复确认卡片（`sessionAutoResume/*`）、思考过程一键翻译/原文切换（`cotTranslation/*`）、树形 `timeline` 任务进度/阶段报告卡片，以及工作台只读「原始事件检查器」标签。
  - 多文件拖拽与剪贴板截图上传（单文件 20 MiB）、零 `eval` 文件树与预览头内部拖拽入对话（自动插入 `@path` 引用或暂存图片附件）、右侧工作台 Tab 拖拽重排与持久化左右双分栏对照、待发送消息队列（编辑/立即插队/取消）、`/` 斜杠指令与 `@` 文件/会话内联补全、用户消息凭证密文遮挡、统一 Diff 与交付物卡片、Plan Mode 与 Goal 状态栏、Subagent 子代理树、Agent Teams 任务看板、Workflow 折叠卡片与原生 SSH 远程执行主机选择器（`execHostOption/*`）。
  - 纯 Rust 零 `eval` / 零 `innerHTML` 的多格式文件富预览与 GFM Markdown 渲染引擎（`FilePreviewPane`，全端兼容 Desktop + WASM）：支持 TOC 文档大纲、预览/分屏/源码三态切换、HTML 安全沙箱双模式预览（默认纯静态 `<iframe sandbox="" srcdoc>` + 显式 `allow-scripts` 交互开关，严禁 `allow-same-origin`）、纯 Rust 多 Sheet 电子表格（`.xlsx`/`.xls`/`.xlsb`/`.ods`，基于 `calamine`）、零解压轻量 `.docx`/`.pptx`/`.epub` 阅读器（`zip` + `roxmltree`）、安全 HTTPS 与工作区相对路径图片预览、相对 `.md` 文档跳转、16 语言词法高亮、LaTeX → MathML 数学公式、Mermaid 结构化图表、CSV/TSV 表格、JSON 折叠树与 10 MiB 只读 PDF 内嵌预览（含版本/页数徽标与外部打开）。
  - 统一「消息与机器人」工作台：整合单向 Webhook / Web Push 推送通知与实时 `imConnector/*` 双向飞书/Lark 与 QQ 官方机器人管理（纯 Rust SVG 二维码扫码创建、凭证接入、用户/群聊白名单、默认 Agent Preset/Model/工作目录绑定与一键权限/发布就绪体检）。
  - 工作区三标签代码中心（**文件 | Git | PR / MR**）与 **Local-First 本机项目 / 远端工作区** 自由切换：`⌘O` 直接打开本地项目，支持轻量内联编辑（`⌘S` 乐观锁原子保存 + 2 秒磁盘变更刷新提示）、纯 Rust 拓扑泳道 `<svg>` 多分支提交图、Unified / Split 双栏 Diff、本地 Git 暂存/取消暂存/切分支/Fetch/Pull（`--ff-only`）与「AI 生成 Commit」，本地直调 `gh` / `glab` 审查 PR/MR（自动继承本机 VPN 与企业证书），并保留远端上游 Forge PR/MR 审查中心。
  - 交互式 ANSI/VT100 24 位真彩色虚拟终端（`terminal/attach`）+ 全局保活 Desktop 本机 PTY（切页/切标签不断连，完整继承本地 `zsh` / Starship）+ 底部可折叠快捷本机终端抽屉（`⌃\``）、`OSC 7` 动态 `cd` 目录同步、`DEC ?2004` 安全多行 Bracketed Paste、`onresize` 防抖自动 Fit、60fps 合帧与 O(1) 历史行记忆化渲染、9 套终端配色 + CoreText Nerd Font 自动解析 + macOS 一键同步 iTerm2 / Terminal 配色字体与 `.itermcolors` 导入、一键外跳 iTerm2 / Terminal、可选仅监听 `127.0.0.1` 的本机 Agent 节点（`local-agent.sh`）、后台任务流（`job/follow`）、自动化定时任务（`schedule/*`）与扩展中心。
  - **桌面端与移动端能力分层、会话接力（`/handoff`）与远程操控 Mac（`/rc`）**：
    - 客户端形态能力分层（`platform.rs`）：桌面端保留完整 IDE 级工作台（交互式终端、本地编辑、自由拖拽双分栏、底层配置）；移动端瘦身为高频 5 Tab 导航（`会话 | 文件 | 任务 | 节点 | 设置`），隐藏不适合手机手敲的 Docker PTY 并整合「定时任务 + 后台任务监控」，文件/Git/PR 聚焦只读竖屏阅读与单栏 Unified Diff，底层参数折叠至「高级设置（建议桌面端操作）」。
    - 零手输配对与一键会话接力（`session-handoff` + `/handoff`）：桌面端输入 `/handoff` 或点击顶栏「转到手机」发布短 TTL 接力并签发 60 秒单次消费配对码（二维码/深链 `dsh://pair?...` 绝不含永久 Token，扫码或粘贴后原子换取可独立吊销的设备 SHA-256 Token）；已连同一云端节点的手机端无需扫码即可直接看到顶部「桌面端发来会话 [一键接管]」横幅。
    - 出站 WSS 远程操控 Mac 桌面端（`desktop-bridge` + `/rc`）：Mac 本机 Agent 严格保持仅监听 `127.0.0.1:23081`，仅在显式开启 `/rc on` 或界面开关时由守护进程（`desktop-bridge-agent.mjs`，默认 4 小时自动断开、可选 `caffeinate -i` 防休眠不关锁屏、退出桌面端自动断开）向公网 `dsh-server` 建立认证出站 WSS 隧道——无需 Mac 公网 IP、不占用 iOS VPN 槽位（零代理冲突）；手机端自动发现在线 Mac 节点，一键切入即可透明复用 100+ RPC 与 `/api/remote.mux` 实时操控 Mac 本地项目会话。
- **生产级自托管安全与运维**：
  - 容器仅映射宿主机回环 `127.0.0.1:23080->3080`，配合 Host/Origin 信任栅栏（`DSH_TRUSTED_HOSTS`），不暴露明文公网端口。
  - 多设备独立可吊销令牌（`auth-tokens.json` 仅存 SHA-256 摘要，绝不落盘明文），吊销单设备即刻同时失效其 Bearer 与 Web Cookie（免重启），附带脱敏 JSONL 认证审计日志（`auth-audit.jsonl`）。
  - 基于 SQLite Online Backup API + `PRAGMA integrity_check` 的在线一致性备份，双层拦截 `.env*` 与 SSH/TLS 私钥。
  - 受控仓库克隆（`POST /api/workspace.clone`），强制限定 `/workspaces` 内并禁用 `core.hooksPath` 与不安全协议。
  - 零第三方依赖纯 Node `node:crypto` 实现的 RFC 8292 VAPID ES256 + RFC 8291 `aes128gcm` Web Push，以及强制 HTTPS + 防 SSRF 的多通道 Webhook（飞书、Telegram、Bark、通用 HMAC-SHA256）。
- **100% 中英双语与工程质量门禁**：
  - 全端运行时即时切换简体中文 / English，由自动化 SSR 零中文泄漏门禁守护。
  - Rust 生产代码零 `.unwrap()` / `.expect()`；Desktop 与 Web 全程零 `eval` / `innerHTML`。

---

## 目录结构

```text
dsh-stack/
├── README.md                       # 英文主页说明
├── README.zh-CN.md                 # 简体中文说明（本文件）
├── LICENSE                         # MIT 许可证
├── docs/
│   ├── architecture.md             # 整体架构与前后端边界
│   ├── server-deployment.md        # Docker 部署、反代、备份回滚与 LSP/IM 运维手册
│   ├── wire-protocol.md            # DSH HTTP + WS Mux + 扩展协议完整规范
│   └── mobile-and-web.md           # macOS / TUI / iOS / Android / Web PWA 全端指南
├── scripts/
│   └── verify-upstream-compat.{mjs,sh}  # 上游 deepseek-harness 同步兼容性巡检脚本
├── server/                         # 无前端 API Server Docker 编排与纯 Host 插件
│   ├── Dockerfile                  # 多阶段构建 + Rust/TS/Python 工具链 + 无头 Chromium
│   ├── docker-compose.yml
│   ├── entrypoint.sh
│   ├── profile/
│   │   ├── api-server.patch.yml    # 核心无前端 Host 叠加层
│   │   ├── lsp.patch.yml           # 默认启用的 Host LSP（Rust / TS / Python）
│   │   ├── browser-use.patch.yml   # 按需启用的 Playwright MCP 无头浏览器
│   │   ├── forge.patch.yml         # 按需启用的纯 Host Forge 栈（GitHub / GHES / 私有自托管 GitLab）
│   │   ├── im-connector.patch.yml  # 按需启用的飞书/Lark、QQ 与 Telegram 纯 Host 遥控层（`imConnector/*`）
│   │   ├── experimental.patch.yml  # 按需启用的纯 Host 实验能力套件（崩溃恢复、历史搜索、Hooks、Ralph、Auto Review、思考翻译、Timeline）
│   │   ├── exec-host.patch.yml     # 按需启用的纯 Host SSH 远程执行主机叠加层（`execHostOption/*`）
│   │   └── plugins/
│   │       ├── api-server-runtime/ # 同源 PWA 托管、/api/git/*、/api/workspace.clone、/api/ops/status
│   │       ├── static-token-auth/  # 多设备 SHA-256 鉴权 + HttpOnly Cookie + 审计日志
│   │       ├── notification-relay/ # 多通道 Webhook + 纯 Node RFC 8291 Web Push
│   │       ├── session-handoff/    # 短 TTL 会话接力信令与 60s 一次性扫码配对码
│   │       └── desktop-bridge/     # 零外部依赖 RFC 6455 出站 WSS 反向桥接中继（/api/bridge/*）
│   ├── scripts/                    # deploy-cu.sh, backup-cu.sh, manage-tokens.sh, configure-im.sh, sync-shell-config.sh, local-agent.sh, desktop-bridge-agent.mjs
│   └── tests/                      # 服务端单元测试（node --test）
└── client/                         # Rust Workspace（Edition 2024，MSRV 1.88）
    ├── crates/dsh-client-rs/       # Native + WASM 通用 Typert HTTP & WS Mux 协议库
    ├── crates/dsh-tui/             # 纯终端 CLI 与交互式 ratatui TUI
    ├── apps/dsh-app/               # Dioxus 0.7 + dioxus-shadcn 全平台图形客户端
    └── scripts/                    # macOS / Web PWA / iOS / Android 构建与实测脚本
```

---

## 快速开始

### 1. 部署无前端 API Server（Linux Docker）

将 `dsh-stack/` 放置在上游 `deepseek-harness` 根目录（通过 `.git/info/exclude` 排除以保持上游工作区零污染）：

```bash
# 1. 在目标 Linux 服务器初始化 /data/dsh-server/.env（chmod 600）
#    DEEPSEEK_API_KEY=sk-...
#    DSH_API_TOKEN=$(openssl rand -hex 32)
#    DSH_TRUSTED_HOSTS=127.0.0.1:23080,localhost:23080,dsh.example.com

# 2. 通过 SSH + rsync + Docker BuildKit 一键构建并部署
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/deploy-cu.sh

# 3. 仅同步 profile/插件配置并秒级热重启（免重建基础镜像）
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/deploy-cu.sh --no-build

# 4. 管理多设备可吊销令牌与查看脱敏审计日志
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/manage-tokens.sh add "MacBook Pro"
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/manage-tokens.sh audit --tail 20
```

在 `127.0.0.1:23080` 前配置任意 TLS 反向代理（Caddy / Nginx / Pingora，透传 `Host` 与 WebSocket Upgrade），或直接通过 SSH 隧道（`ssh -N -L 23080:127.0.0.1:23080 <your-ssh-host>`）接入。详见 [docs/server-deployment.md](./docs/server-deployment.md)。

### 2. 构建与运行多端客户端

**前置依赖**：Rust `1.88+`、`dioxus-cli`（`dx 0.7+`）。仓库已预编译并提交 `app.generated.css`；如修改了 Tailwind 样式类，设置环境变量 `DIOXUS_UI_ROOT` 指向本地 [`dioxuspress/dioxus-ui`](https://github.com/dioxuspress/dioxus-ui) 即可重新编译 CSS。

```bash
# 运行全部 Rust 单测、SSR 门禁与 Clippy
cargo test --manifest-path client/Cargo.toml --workspace --lib --bins
cargo clippy --manifest-path client/Cargo.toml --workspace --lib --bins -- -D warnings

# macOS 桌面端（打包 .app 与 .dmg，可加 --install --open 自动安装并启动）
bash client/scripts/bundle-macos.sh --install --open

# 纯终端 CLI 与全屏 TUI
cargo build --manifest-path client/Cargo.toml -p dsh-tui --release
./target/release/dsh-tui --url https://dsh.example.com --token "$DSH_API_TOKEN" health
./target/release/dsh-tui

# 同源 Web (WASM) PWA 构建并同步发布至服务端
DSH_REMOTE_HOST=<your-ssh-host> bash client/scripts/deploy-web-cu.sh

# iOS 模拟器 / 真机
bash client/scripts/run-ios-sim.sh
bash client/scripts/run-ios-device.sh --check-only

# Android Arm64 Release APK（纯命令行 SDK/NDK，无需 Android Studio）
bash client/scripts/build-android.sh --check-only
bash client/scripts/build-android.sh --release
```

### 3. 上游同步兼容性巡检

每次在上游 `deepseek-harness` 执行 `git pull` 后，重新构建部署前先执行一键巡检：

```bash
bash dsh-stack/scripts/verify-upstream-compat.sh
# 或 1 秒快速静态 + 服务端单测：
bash dsh-stack/scripts/verify-upstream-compat.sh --fast
```

---

## 详细文档

- [架构设计与前后端边界](./docs/architecture.md)
- [服务端 Docker 部署与运维指南](./docs/server-deployment.md)
- [DSH Typert 线协议与扩展路由规范](./docs/wire-protocol.md)
- [多端客户端（macOS / TUI / iOS / Android / Web PWA）构建手册](./docs/mobile-and-web.md)

## 致谢

- 核心 Agent 运行时基于 [DeepSeek Harness (`dsh`)](https://github.com/deepseek-ai/deepseek-harness)
- 多端界面与设计体系基于 [Dioxus 0.7](https://dioxuslabs.com/) 与 [dioxus-shadcn (`dioxuspress/dioxus-ui`)](https://github.com/dioxuspress/dioxus-ui)

## 开源许可

[MIT](./LICENSE)
