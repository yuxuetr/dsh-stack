# DSH 自托管纯 API Server + Dioxus 多端客户端架构规划

## 1. 背景与目标

`deepseek-harness`（`dsh`）的核心能力（Cordis 微内核、Agent Loop、Session v4 持久化、工具沙箱、MCP、Skill、插件管理器、Typert API 网关）全部运行在 Node.js Host 侧；而官方桌面客户端 `apps/desktop` 基于 Electron + 浏览器侧 80+ React 插件，体积与内存开销较重，且无法原生运行在 iOS/Android 移动端。

本方案采用**前后端彻底解耦的远程薄客户端架构**：

- **Server 端（Headless API Server）**：运行在 Linux 服务器的 Docker 容器中，承载完整的 `dsh` Agent 内核、工具沙箱、MCP、Skill、插件管理与持久化 Session，彻底剥离 `apps/web` 与 60+ 浏览器 UI 插件。
- **Client 端（Dioxus 0.7 + `dioxus-shadcn` 0.9）**：纯 Rust 实现的轻量跨端客户端（Desktop / Mobile / Web），通过 `dsh-client-rs` 直连一个或多个 DSH Server 的 HTTP `/api/*` 与 WebSocket `/api/remote.mux` 协议。

## 2. 目录与 Git 隔离约定

所有自定义文档、服务端配置、Docker 编排、多端客户端与脚本均不纳入上游 `deepseek-harness` 的 Git 追踪，通过上游 `.git/info/exclude` 本地忽略；同时 `dsh-stack/` 自身维护独立的本地 Git 仓库（`dsh-stack/.git`，主干 `main`）及上游兼容性巡检护栏（`dsh-stack/scripts/verify-upstream-compat.sh`）：

```text
<repo_root>/
├── TODOs.md                        # 标准化项目进度清单（上游本地排除）
└── dsh-stack/                      # 独立 Git 仓库（上游本地排除）
    ├── docs/
    │   ├── architecture.md         # 本文件：整体架构与边界
    │   ├── server-deployment.md    # Linux Docker 24×7 云端工作站部署与运维手册
    │   ├── wire-protocol.md        # DSH HTTP + WS Mux + 通知/运维扩展协议规范
    │   └── mobile-and-web.md       # macOS / TUI / iOS / Android / Web PWA 多端指南
    ├── scripts/
    │   └── verify-upstream-compat.{mjs,sh}  # 上游同步一键兼容性巡检
    ├── server/                     # 无前端 API Server 配置、插件与容器编排
    │   ├── Dockerfile              # 含 Rust/TS/Python 工具链、LSP 与 headless Chromium
    │   ├── docker-compose.yml
    │   ├── entrypoint.sh
    │   ├── profile/
    │   │   ├── api-server.patch.yml
    │   │   ├── lsp.patch.yml       # 默认启用的 Rust/TS/Python Host LSP
    │   │   ├── browser-use.patch.yml  # opt-in Playwright MCP 无头浏览器
    │   │   ├── forge.patch.yml        # opt-in 纯 Host Forge 栈（GitHub / GHES / 自托管 GitLab）
    │   │   ├── im-connector.patch.yml # opt-in 飞书/Lark、QQ 与 Telegram 纯 Host 遥控（imConnector/*）
    │   │   ├── experimental.patch.yml # opt-in 纯 Host 实验能力套件（崩溃恢复/历史搜索/Hooks/Ralph/Auto Review/CoT 翻译/Timeline）
    │   │   ├── exec-host.patch.yml    # opt-in 纯 Host SSH 远程执行主机（execHostOption/*）
    │   │   └── plugins/
    │   │       ├── api-server-runtime/  # SPA/PWA 托管、/api/git/*、/api/workspace.clone、/api/ops/status
    │   │       ├── static-token-auth/   # 多设备可吊销 Token + HttpOnly Cookie + 脱敏审计
    │   │       ├── notification-relay/  # 多通道 Webhook + 纯 Node RFC 8291 Web Push
    │   │       ├── session-handoff/     # 短 TTL /handoff 接力信令 + 60s 单次配对码
    │   │       └── desktop-bridge/      # 零外部依赖 RFC 6455 出站 WSS 远程桌面中继（/api/bridge/*）
    │   ├── scripts/                # deploy-cu.sh, backup-cu.sh, manage-tokens.sh, configure-im.sh, sync-shell-config.sh, local-agent.sh, desktop-bridge-agent.mjs
    │   └── tests/                  # 服务端自动化单测（node --test）
    └── client/                     # Rust Workspace (dsh-client-rs, dsh-app, dsh-tui)
```

## 3. Server / Client 边界决策

| 能力模块 | 归属 | 说明 |
|---|---|---|
| Agent Loop / LLM / Compaction / Subagent / Team / Worktree | **Server** | 由 `dsh-base`、`agent-preset` 与纯 Host 插件提供 |
| Tools / Shell / Sandbox (`bwrap` + `landlock-run`) / Terminal | **Server** | 直接运行在容器内 Linux 环境中，内置 Rust/TS/Python 工具链 |
| Host LSP（Rust / TypeScript / Python）与无头 Chromium（opt-in） | **Server** | 通过 `lsp.patch.yml` / `browser-use.patch.yml` 在服务端按需挂载 |
| Plugins (`dsh-plugin-manager`) / Market / Skills / MCP | **Server** | 统一安装在 Server 的 `$DSH_HOME` 下，多端共享 |
| Session 持久化 (`v4 JSONL` + SQLite) / 附件 / 定时任务 | **Server** | 持久化到宿主机 `/data/dsh-server/data` |
| HTTP `/api/*` + WS `/api/remote.mux` + 流式文件上传 | **Server** | 保留纯 Node 入口的 `host-webserver`、`client-connection`、`client-file-upload`、`api-gateway`、`api-remotes` 与全部 `api-*-controller` |
| 静态前端 / 浏览器插件表 / React UI (`apps/web`, `client-modules`, `client-ui-*`) | **移除** | 无前端 Server 彻底不加载、不构建浏览器插件 |
| 多设备鉴权与脱敏审计（`static-token-auth`） | **Server 扩展** | 支持主 Token、可独立吊销设备 Token 与同源 `HttpOnly` Cookie |
| 后台事件中继（`notification-relay`） | **Server 扩展** | 飞书/Telegram/Bark/通用 HMAC Webhook + 纯 Node RFC 8291/8292 Web Push |
| IM 遥控（飞书/Lark、QQ、Telegram，`im-connector.patch.yml`） | **Server 可选扩展** | 默认关闭（opt-in，纯 Host `client-ui-im-connector` 不引入 `./client`），强制白名单 |
| Git 只读浏览与 Forge PR/MR Host（`/api/git/*`、`forge.patch.yml`） | **Server 扩展 / 可选 Host** | `/api/git/*` 受控只读（零 Shell + 工作区沙箱）；`DSH_ENABLE_FORGE=1` 挂载上游纯 Host Forge 栈与 `gh`/`glab` CLI（持久化凭证 + 企业 CA 根证书合并） |
| 会话接力与出站 WSS 桌面桥接（`session-handoff` / `desktop-bridge`） | **Server 扩展 + Mac 守护** | `session-handoff` 提供 60s 单次配对码与零扫码 `/handoff` 信令；`desktop-bridge`（`DSH_ENABLE_BRIDGE=1`）接受 Mac 主动出站 WSS 隧道（无需 Mac 公网 IP、不占 iOS VPN 槽位），透明转发 HTTP RPC 与 `/api/remote.mux` 至 Mac `127.0.0.1:23081` Local Agent |
| 跨端形态分层、对话渲染、审批弹窗、代码中心与远程接管 UI | **Dioxus Client** | 基于 Dioxus 0.7 + `dioxus-shadcn` 0.9（Desktop / Web PWA / iOS / Android）与 `dsh-tui`，按 `ClientFormFactor` 分离桌面 IDE 工作台与移动端高频 5 Tab 轻量交互，100% 中英双语，零 Electron / 零 `eval` |

## 4. 演进成果总览

1. **云端 24×7 工作站（`https://dsh.example.com`）**：完整 Headless DSH API Server + Rust/TS/Python 工具链与 Host LSP + Headless Chromium + 多设备可吊销认证 + 在线 SQLite 备份与一键回滚 + Webhook/Web Push 后台通知 + `session-handoff` / `desktop-bridge` 跨端协同中继。
2. **Rust 线协议库与终端客户端（`dsh-client-rs` + `dsh-tui`）**：完整覆盖 Typert HTTP + WS Mux 全命名空间、桥接节点路由（`for_bridge_node`）、代理穿透、前台快连与无头 CLI/全屏 TUI。
3. **跨端图形客户端（`DSH Desktop` / `DSH`）**：单一 Rust 代码库产出 macOS 原生 `.app`/`.dmg`（含 Local-First 工作流、本机 PTY、回环 Local Agent 与 `/rc` 远程桥接）、同源 Web PWA（含 Service Worker 后台推送）、iOS 真机原生客户端（含 `dsh://` 深链与移动端瘦身 5 Tab 交互）与 Android Release Arm64 APK。
