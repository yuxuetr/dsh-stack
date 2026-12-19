# Linux Docker 化 DSH 纯 API Server 部署与运维指南

## 1. 推荐服务器环境与部署约束

| 项目 | 推荐规格 | 部署约束 |
|---|---|---|
| OS / 内核 / 架构 | Ubuntu / Debian Linux `5.15+` (`x86_64` 或 `arm64`) | 支持 Linux `flock` 与 `Landlock` 沙箱 |
| 内存 | ≥ 8 GiB RAM（或配置适量 Swap） | 首次 Docker 镜像构建限制 Node 堆内存（`--max-old-space-size=3072`）防止 OOM |
| 数据盘 | 建议独立数据卷 `/data/dsh-server/`（≥ 20 GB 可用空间） | 所有源码、会话持久化卷、备份归档与工作区统一放在 `/data/dsh-server/` |
| Docker / Compose | Docker `24+` + Compose v2 (`docker compose`) | 支持 BuildKit 缓存挂载（`DOCKER_BUILDKIT=1`） |
| 端口与网关隔离 | 仅监听宿主机回环 `127.0.0.1:23080->3080` | 避免裸奔明文公网 HTTP，公网经由 TLS 反向代理（Caddy / Nginx / Pingora）或 SSH 隧道访问 |

## 2. 纯 API Server 的插件裁剪清单

基于 `dsh-base` + `api-server.patch.yml` 组装，彻底脱离 `apps/web` 与 `dsh-web-frontend`：

### 保留的核心 Host 侧行
- **传输与路由底座**：`host-webserver`、`client-connection`（仅 Node 入口）、`client-file-upload`（仅 Node 入口）、`api-remotes`、`static-token-auth`（自定义常驻认证插件）、`api-server-runtime`（替代 `dsh-web-app`，提供受 `appReady` 门控的 `/healthz`）
- **BFF 控制器**：`api-session-controller`、`api-workspace-controller`、`api-settings-controller`、`api-workspace-files`、`api-terminal-controller`、`api-job-controller`、`host-directory-picker-browse`（纯后端目录浏览，不依赖桌面原生弹窗）、`host-plugin-inventory`
- **业务增强服务**：`workspace`、`session-reference`、`file-reference-local`、`session-query-sqlite`（持久化 FTS5 索引 `/var/lib/dsh/session-query.sqlite`，`openAt: first-search`）、`session-stats`、`session-turn-outline`、`workspace-changes`、`deliverable-file-references`、`schedule`、`mcp-manager`（直接暴露 `ctx.remote.mcpManager`；移除依赖浏览器 `connectorAccounts` 的 `mcp-account` 以保证零未激活告警）、`subagent-model-selection-settings`、`cordis-host-runner`、`dsh-plugin-manager`
- **Agent Presets**：复用 `packages/bundle/web-app/presets/{standard,chat,ptc,minimal,cordis}.patch.yml`（均已验证零 UI 依赖）

### 彻底移除的浏览器侧行
- `web-runtime`（`@deepseek-ai/dsh-web-app`，避免强制解析 `apps/web/dist/index.html` 与 `open` 浏览器）
- `host-frontend-static`、`client-modules`、`client-hmr`、`client-script-realm*`、`client-remote-connection`
- 全部 60+ `client-ui-*` 行（若后续客户端需要跨端未读计数，仅可按需单独引入 `client-ui-session-status` 的 Node 入口）

## 3. 容器网络与 `dsh-host-webserver` 绑定细节

`dsh-host-webserver` 硬性禁止绑定 `0.0.0.0` / `::`（通配地址在加载时直接报错），而在 Docker bridge 网络中绑定 `127.0.0.1` 又无法被宿主机端口映射访问。因此采用官方容器模式：

1. `entrypoint.sh` 启动时通过 `hostname -i | awk '{print $1}'` 读取容器 `eth0` 具体私网 IP，传入 `--host`。
2. 端口映射限定在宿主机回环：`127.0.0.1:23080:3080`。
3. `trustedHosts` 通过环境变量 `DSH_TRUSTED_HOSTS` 注入（默认包含 `127.0.0.1:23080`、`localhost:23080`，后续接入反代域名时追加域名，例如 `dsh.example.com`）。

## 4. 认证策略（面向远程 Dioxus 客户端）

默认的 `dsh-host-authentication-token` 每次重启进程都会生成新的随机 launch token（内存中 `PROCESS_LAUNCH_TOKENS`），且 `/api/remote.mux` 断线后即吊销当次 API Cookie。对于长期运行的远程容器服务不够友好。

已实现轻量 Cordis 插件 `static-token-auth`（位于 `dsh-stack/server/profile/plugins/static-token-auth/`，纯 Node ESM 零构建）：
- **主密钥向后兼容**：从环境变量 `DSH_API_TOKEN`（要求长度 >= 32 UTF-8 字节、无空白字符，SHA-256 摘要 + `crypto.timingSafeEqual` 恒定时间比对）读取内置 `primary` 密钥，兼容原有单 Token 模式与旧版 v1 Cookie。
- **多设备独立吊销（`auth-tokens.json`）**：支持在 `/var/lib/dsh/auth-tokens.json` 维护多台设备的带标签 Token（磁盘仅保存 SHA-256 摘要，绝不落盘明文）并通过 `statSync` 变更即时热重载；Web 会话 Cookie 按设备派生为 `<tokenId>.<hmac>`，吊销某台设备后其 Bearer 与 Cookie 均在零重启下立即返回 `401`，不影响其他设备。
- **脱敏认证审计日志（`auth-audit.jsonl`）**：结构化 JSONL 仅记录 `ts`/`event`/`mechanism`/`tokenId`/`label`/`method`/`path`（剥离 query）/来源 `ip`（`0600` 权限，5 MiB 自动轮转），绝不写入明文 Token 或 Cookie。
- **统一 Owner 作用域与源站防护**：HTTP `/api/*`、WS `/api/remote.mux` 与浏览器同源 Cookie 均签发同一常驻 `owner` `PeerScope`（`interactions: 'answer'`），保留 `trustedHosts` Host/Origin 信任栅栏；未设置 `DSH_API_TOKEN` 时启动 fail-loud 拒绝运行。

## 5. Docker 多阶段构建策略

为控制镜像体积并复用构建缓存：

- **传输阶段（`deploy-cu.sh`）**：通过 `rsync` 同步仓库到 `/data/dsh-server/src`，排除 `.git`、`node_modules`、`**/lib`、`**/dist`、`apps/desktop-tauri`、`snapshots`、`docs` 及各包 `tests/`；保留工作区 `package.json` 满足 `pnpm install --frozen-lockfile` 与 `tsconfig.host.json` 校验。
- **Builder 阶段（`node:24-bookworm-slim`）**：
  - 安装 `git`、`ca-certificates`、`build-essential`、`musl-tools`、`python3` 与 `pnpm@11.28.5`。
  - 仅复制上游仓库源码（不含 `dsh-stack/`），后续修改 `dsh-stack/server/` 配置文件、插件或脚本时可直接命中完整 `builder` 缓存。
  - 执行 `pnpm install --frozen-lockfile`（挂载 BuildKit pnpm store 缓存）。
  - 编译 `@deepseek-ai/node-addon-system` 的 `linux-x64` 原生产物（`glibc/musl system.node` + 静态 `landlock-run`）。
  - 执行 `pnpm exec tsx scripts/compile-referenced-projects.ts host-libraries`（生成 56 个包 Typert 产物与 Host 侧构建），再显式为 4 个未标记 `hostPhase: true` 的双面服务端包执行 `tsdown --config-loader native`：`@deepseek-ai/dsh-typert-registry`、`@deepseek-ai/dsh-api-gateway`、`@deepseek-ai/dsh-client-connection`、`@deepseek-ai/dsh-client-file-upload`。
  - 删除构建期源码（`apps/desktop`、`apps/web`、`website`、`benchmarks`、`python`、`*.tsbuildinfo`）。
- **Runtime 阶段（`node:24-bookworm-slim`）**：
  - 安装运行时工具：`bash`、`bubblewrap`、`ca-certificates`、`curl`、`git`、`openssh-client`、`procps`、`ripgrep`、`tini`、`pnpm@11.28.5`（供 `dsh-plugin-manager` 运行时在线安装插件）。
  - 从 `builder` 复制 `/app`，再单独 `COPY dsh-stack/server /app/dsh-stack/server`。
  - 使用 `tini` + `entrypoint.sh` 启动，配置 `HEALTHCHECK` 探活 `/healthz`。

## 6. 持久化目录规划（`/data/dsh-server/`）

```text
/data/dsh-server/
├── .env                    # DEEPSEEK_API_KEY、DSH_API_TOKEN、DSH_TRUSTED_HOSTS 等（chmod 600）
├── docker-compose.yml      # 编排文件（固定 image: dsh-server:latest，只读挂载 profile 热重载）
├── src/                    # rsync 同步过来的源码与 dsh-stack/server/
├── data/                   # 挂载到容器内 DSH_HOME=/var/lib/dsh（会话、session-query.sqlite、auth-tokens.json、auth-audit.jsonl、凭证、profile、已装插件、skills）
├── web-dist/               # 只读挂载到 /var/lib/dsh-web（同源 Web WASM + PWA 静态资源）
├── backups/                # 在线备份归档与 .sha256（chmod 700 / 600，绝不含 .env）
└── workspaces/             # 挂载到容器内 /workspaces（Agent 操作的项目工作目录）
```

## 7. 远程安全接入与日常运维（已验证）

### 7.1 方式一：公网 HTTPS/WSS 反向代理（推荐默认）

使用任意支持 HTTP/1.1 WebSocket Upgrade 与 `Host` 透传的反向代理（如 Caddy、Nginx 或 Pingora）将 `https://dsh.example.com` 代理至 `127.0.0.1:23080`：

- **服务端放行（`/data/dsh-server/.env`）**：
  `DSH_TRUSTED_HOSTS=127.0.0.1:23080,localhost:23080,dsh.example.com`
- **反向代理必需特性**：
  - `:80` 自动 `301` 跳转至 `https://dsh.example.com`；
  - 透传原始 `Host`（含 HTTP/2 `:authority` → `Host` 归一化）与 `Authorization: Bearer` 头；
  - 原生支持 `/api/remote.mux` HTTP/1.1 `101 Switching Protocols` WebSocket Upgrade 与双向流式多路复用；
  - 关闭响应缓冲，建议上游读超时 `3600s`；
  - 未鉴权 `/api/*` 与 `/api/remote.mux` 由服务端严格返回 `401`，未授权 `Host` 返回 `403`。
- **Caddy 最小配置参考**：
  ```caddyfile
  dsh.example.com {
    reverse_proxy 127.0.0.1:23080 {
      flush_interval -1
    }
  }
  ```
- **原生客户端代理兼容**：`dsh-client-rs` 原生传输层统一识别 `HTTPS_PROXY`/`HTTP_PROXY`/`NO_PROXY` 与 macOS `scutil --proxy` 系统代理，并在需要时自动为 `tokio-tungstenite` 建立 `HTTP CONNECT` 隧道，确保本机开启系统代理时 HTTP 与 WSS 均稳定直连。

### 7.2 方式二：SSH 本地端口转发（备用调试通道）

如需绕过公网网关调试容器，可通过 SSH 隧道映射本机 `127.0.0.1:23080`：

```bash
# 在本地开启端口转发（前台运行，Ctrl+C 关闭）
ssh -N -L 23080:127.0.0.1:23080 <your-server>
```

随后客户端可切换至 `http://127.0.0.1:23080`（并保持「绕过系统代理直连」开启），启动脚本亦支持 `--tunnel` 参数切回隧道模式：

```bash
# 默认公网 HTTPS/WSS 启动 Desktop 客户端
DSH_REMOTE_HOST=<your-server> DSH_DEFAULT_BASE_URL=https://dsh.example.com \
  bash dsh-stack/client/scripts/run-desktop-cu.sh

# 显式使用 SSH 隧道回退模式
DSH_REMOTE_HOST=<your-server> bash dsh-stack/client/scripts/run-desktop-cu.sh --tunnel
```

### 7.3 常用运维、备份回滚与多设备令牌管理

所有远程运维脚本均通过环境变量 `DSH_REMOTE_HOST`（目标 SSH 主机别名）与 `DSH_REMOTE_DIR`（默认 `/data/dsh-server`）定位目标服务器：

```bash
export DSH_REMOTE_HOST=<your-server>

# 同步代码、重建镜像并重启 dsh-server（自动打 :previous 与 :vYYYYMMDD-HHMMSS 版本标签并保留最近 3 个）
bash dsh-stack/server/scripts/deploy-cu.sh

# 仅同步 profile/插件配置并秒级热重启（免重建镜像）
bash dsh-stack/server/scripts/deploy-cu.sh --no-build

# 查看可用镜像版本标签 / 一键回滚至上一可用镜像（不影响同机其他容器）
bash dsh-stack/server/scripts/deploy-cu.sh --list-tags
bash dsh-stack/server/scripts/deploy-cu.sh --rollback

# 在线安全备份 data（SQLite Online Backup API + PRAGMA integrity_check，排除 .env，默认保留 14 天）
bash dsh-stack/server/scripts/backup-cu.sh
bash dsh-stack/server/scripts/backup-cu.sh --list
bash dsh-stack/server/scripts/backup-cu.sh --verify <dsh-backup-YYYYMMDD-HHMMSS.tar.gz>
bash dsh-stack/server/scripts/backup-cu.sh --print-cron

# 多设备可吊销 Token 管理与脱敏审计日志查看
bash dsh-stack/server/scripts/manage-tokens.sh list
bash dsh-stack/server/scripts/manage-tokens.sh add "iPhone PWA"
bash dsh-stack/server/scripts/manage-tokens.sh revoke <token-id>
bash dsh-stack/server/scripts/manage-tokens.sh audit --tail 30

# 执行全量公网端到端实测（含 Rust 线协议/特性套件 + session/search + PWA 清单 + 多 Token 吊销与审计）
DSH_TEST_URL=https://dsh.example.com bash dsh-stack/client/scripts/test-live-cu.sh

# 单独执行服务端冒烟验证 / PWA 与多 Token 实测
bash dsh-stack/server/scripts/smoke-test.sh
DSH_TEST_URL=https://dsh.example.com bash dsh-stack/server/scripts/test-live-auth-pwa.sh

# 查看服务日志与状态
ssh "${DSH_REMOTE_HOST}" "docker logs --tail 100 dsh-server"
ssh "${DSH_REMOTE_HOST}" "docker ps --filter name=dsh-server"
```

---

## 8. 运行时工具链、受控仓库克隆、只读运维接口与 Git Worktree

- **容器开发工具链**：`dsh-server` 运行时镜像已内置 `git`、`rg`、`fd`（`/usr/local/bin/fd`）、`jq`、`sqlite3`、`python3` / `python3-venv`、`tree`、`unzip`、`less`，Agent 在远端工作区可直接执行代码搜索、脚本验证与数据检查。
- **持久化 SSH 与 Git 配置**：`entrypoint.sh` 启动时自动初始化 `$DSH_HOME/ssh`（`0700`）与 `known_hosts`（`0600`），软链 `/root/.ssh -> $DSH_HOME/ssh`，并设置 `GIT_CONFIG_GLOBAL=$DSH_HOME/gitconfig` 与 `GIT_SSH_COMMAND`（`StrictHostKeyChecking=accept-new`）。容器重建后用户配置与已知主机保持不丢失；`backup-cu.sh` 已配置双重防线（路径排除 + 私钥内容扫描）严禁打包 `.env*`、`ssh/id_*`、`*.pem`/`*.key` 及任意私钥文件。
- **标准本地 Profile Bundle（`dsh-api-server-bundle`）**：`dsh-stack/server/profile/` 作为标准 Profile Bundle 由 `init-profile.mjs` 挂入 `$DSH_HOME/profiles/api-server`，确保 `mcp-manager`、`plugin-market`、`worktree`、`rewind`、`sidechat` 等 API Server 插件均处于可编辑层，客户端可直接通过 `settings/mutate` 可视化增删改 MCP Server 配置。
- **受控工作区克隆（`POST /api/workspace.clone`）**：挂载在 `connection` 鉴权栅栏下，严格校验真实路径位于 `/workspaces` 内，仅允许 `https://` / `http://` / `ssh://` 与标准 SCP 风格仓库地址，强制禁用 `file://`/`ext::` 协议与 `core.hooksPath=/dev/null`、120s 超时、16 KiB 输出截断与 URL 凭据脱敏。
- **只读运维与安全状态（`GET /api/ops/status`）**：挂载在 `connection` 鉴权栅栏下（匿名返回 `401`），只读挂载 `./backups:/var/lib/dsh-backups:ro`，返回数据/工作区磁盘占用、最近备份文件名与 SHA-256 校验状态、脱敏设备 Token 清单（仅含 `id/label/status/createdAt/revokedAt`，绝不返回明文与哈希）及最近 12 条脱敏审计摘要；所有凭证写操作严格保持 SSH-only（`manage-tokens.sh`）。
- **Git Worktree 多会话隔离**：默认启用纯 Host 侧 `@deepseek-ai/dsh-experimental-worktree`（自动挂载 `sandbox-policy-git` 与归档自动回收）与 `@deepseek-ai/dsh-experimental-tool-worktree`（提供 `enter_worktree` / `exit_worktree` 工具）；客户端会话头部与侧边栏自动展示 Worktree 分支与隔离状态徽章，防止同仓库并发会话互相覆盖改动。

---

## 9. 可选纯 Host 侧 IM 机器人遥控（飞书 / Lark、QQ 与 Telegram）

`dsh-stack/server/profile/im-connector.patch.yml` 提供 **默认关闭（opt-in）** 的纯 Host 侧 IM 叠加层（仅挂载纯 Host 入口 `@deepseek-ai/dsh-client-ui-im-connector`，绝不加载浏览器 `./client` 前端模块），且将 IM 请求隔离在独立 `isolate: { http: im }` 域中，不影响主服务端默认 HTTP/Agent 运行时。

### 9.1 启用与回滚开关

在 `/data/dsh-server/.env` 中追加：

```dotenv
# 启用纯 Host 侧 IM 叠加层（飞书/Lark 默认就绪，无 Bot 时零长连接开销）
DSH_EXTRA_PATCHES=/app/dsh-stack/server/profile/im-connector.patch.yml

# 如需同时开放 QQ 平台（可选，默认关闭）
# DSH_IM_ENABLE_QQ=1

# 如需启用 Telegram MTProto 机器人（可选，留空则不挂载）
# DSH_TELEGRAM_BOT_TOKEN=<your-bot-token>
```

保存后执行秒级热重启生效（`init-profile.mjs` 会自动在 profile `node_modules` 中按需软链 IM 包）：

```bash
bash dsh-stack/server/scripts/deploy-cu.sh --no-build
```

如需关闭回滚，仅需从 `/data/dsh-server/.env` 删除或清空 `DSH_EXTRA_PATCHES` 并重新执行 `deploy-cu.sh --no-build`。

### 9.2 飞书 / Lark 接入与安全白名单（CRITICAL）

1. 在飞书开放平台（`open.feishu.cn`）或 Lark（`open.larksuite.com`）创建企业自建应用，开启机器人能力并采用 **WebSocket 长连接**（无需暴露额外 Webhook 端口），授予最小必需权限：`im:message:send_as_bot`、`im:message.p2p_msg:readonly`、`im:message.group_at_msg:readonly`、`im:resource`，并订阅 `im.message.receive_v1`（如需卡片按钮则订阅 `card.action.trigger`）。
2. 通过 `ctx.imConnector.create(...)`（或 `provision` 设备流扫码）创建 Bot；Bot 密钥自动加密存入服务端 `credentials` 存储，Bot 元数据持久化在 `$DSH_HOME/storages` 的 `im_connector` 域。
3. **严格准入白名单（必配）**：
   - 在 `access` 中**严禁同时将 `users` 与 `chats` 留空**（上游约定两者皆空代表放行任意触达 Bot 的发送者）。
   - 生产环境必须显式限定 `access.users: ["ou_..."]`（本人或指定管理员 Open ID）与/或 `access.chats: ["oc_..."]`，并按需设置 `access.writable` 与 `access.dispatch`（指定工作目录、Agent Preset 与模型路由）。
   - 支持聊天内斜杠指令：`/stop`、`/clear`、`/new`、`/status`、`/help`、`/compact`；工具审批仍受服务端安全策略与客户端审批弹窗统一门控。

### 9.3 Telegram 接入注意事项

- 上游 `im-connector` 当前仅注册 `lark` / `qq` 平台；设置 `DSH_TELEGRAM_BOT_TOKEN` 后，叠加层会自动挂载 `@deepseek-ai/dsh-im-telegram-store`（将 MTProto 授权密钥持久化到 `credentials` 并将游标持久化到 `im_telegram` 域，避免容器重启触发 Telegram 频控）与 `@deepseek-ai/cordis-plugin-im-adapter-telegram`。
- 与飞书/Lark 相同，Telegram 机器人必须通过 `ctx.im.sources.provide(...)` 提供明确的 `users` / `chats` 准入白名单后，消息才会被路由至宿主会话；且同一个 Telegram Bot Token 严禁在多实例同时运行（单进程独占游标）。

> 安全规范：`/data/dsh-server/.env` 保持 `chmod 600` 权限，切勿将 `DEEPSEEK_API_KEY`、`DSH_API_TOKEN` 或任何 IM Bot 密钥写入仓库或日志。

### 9.4 IM 白名单安全向导脚手架（`configure-im.sh`）

可使用 `dsh-stack/server/scripts/configure-im.sh` 安全配置远端 `/data/dsh-server/.env` 的 IM 开关（强制要求 `--allow-users` 或 `--allow-chats`，并支持 `--dry-run` 演练与 `--disable` 一键关闭回滚）：

```bash
# 本地演练（零副作用）
bash dsh-stack/server/scripts/configure-im.sh --enable-lark --allow-users ou_example_1 --dry-run

# 写入远端 /data/dsh-server/.env 并重启生效（Telegram Token 推荐通过交互式提示或安全环境注入）
DSH_REMOTE_HOST=<your-server> bash dsh-stack/server/scripts/configure-im.sh --enable-lark --allow-users ou_your_id

# 一键关闭 IM 叠加层
DSH_REMOTE_HOST=<your-server> bash dsh-stack/server/scripts/configure-im.sh --disable
```

---

## 10. 24×7 云端开发工作站（Rust / TS / Python 工具链、Host LSP 与无头浏览器）

`dsh-stack/server/Dockerfile` 已内置完整多语言编译/检查工具链与无头 Chromium（支持通过构建参数 `INSTALL_RUST_TOOLCHAIN=0` / `INSTALL_PLAYWRIGHT_BROWSER=0` 按需裁剪）：

- **语言工具链**：Rust（`rustup` stable + `rustc` / `cargo` / `clippy` / `rustfmt` / `rust-analyzer` + `build-essential`/`pkg-config`/`libssl-dev`）、TypeScript（`tsc` + `typescript-language-server`）、Python（`pyright` / `pyright-langserver` + 独立 `/opt/py-tools` venv 的 `ruff`）。
- **默认 Host LSP（`dsh-stack/server/profile/lsp.patch.yml`）**：受 `DSH_ENABLE_LSP`（默认 `1`）控制，`entrypoint.sh` 启动前校验语言服务器可执行文件并在通过后自动挂载 `@deepseek-ai/dsh-lsp`、`lsp-stdio` 与 `tool-lsp`，Agent 可直接执行跳转定义、查找引用、类型悬停与诊断查询。
- **可选无头浏览器 Playwright MCP（`dsh-stack/server/profile/browser-use.patch.yml`）**：容器已预装 Debian `chromium` 及无沙箱封装脚本 `/usr/local/bin/chromium-headless`（`--no-sandbox --disable-dev-shm-usage`），默认按需开启（`DSH_ENABLE_BROWSER=0`）；在 `/data/dsh-server/.env` 中设置 `DSH_ENABLE_BROWSER=1` 并执行 `deploy-cu.sh --no-build` 即可挂载 `@deepseek-ai/dsh-browser-use` + `@deepseek-ai/dsh-experimental-browser-use-playwright-mcp`。
- **能力探测**：`GET /api/ops/status` 的 `capabilities` 字段以纯布尔值实时汇报 `lsp`、`browserUse`、`imConnector` 与 `toolchains` 就绪状态，绝不泄露密钥或 Token；客户端「服务器」页同步展示工作站能力徽章。

---

## 11. 服务端 Webhook + 浏览器 Web Push 双通道后台通知（`notification-relay`）

`dsh-stack/server/profile/plugins/notification-relay/` 作为纯 Host 插件挂载在 `api-server.patch.yml`，非阻塞监听 `approval/request`（始终调用 `next()`）、`user-questions/request`、`api-session/status`（可配长回合阈值 `minTurnSeconds`）与 `schedule/changed`：

- **多通道 Webhook**：支持飞书机器人（可选签名密钥）、Telegram Bot、Bark（iOS）与通用 HMAC-SHA256 签名 Webhook（`X-DSH-Signature-256`）；配置以 `0600` 原子写入 `$DSH_HOME/notifications.json`，读取接口仅返回 `secretSet: boolean` 永不回显明文；严格强制 `https://` 并拦截内网/回环/元数据 SSRF 地址。
- **标准 Web Push（零第三方依赖）**：基于 Node 原生 `node:crypto` 实现 RFC 8292 VAPID ES256 JWT 签发与 RFC 8291 `aes128gcm` 内容加密，密钥与订阅持久化为 `0600` 的 `$DSH_HOME/web-push-{vapid,subscriptions}.json`，遇到 `404`/`410` 失效端点自动清理。
- **前端联调**：在客户端「设置 → 通知与推送」页签配置并测试 Webhook；在自托管站点（如 `https://dsh.example.com`，含 iPhone Safari 添加到主屏幕的 PWA）中可一键通过零 `eval` `web-sys` `PushManager` 订阅后台系统通知，点击通知自动聚焦/唤醒会话页面。

---

## 12. 独立仓库管理与上游同步巡检（SOP）

`dsh-stack/` 自身初始化为独立的本地 Git 仓库（`dsh-stack/.git`，主干分支 `main`），而父目录上游仓库通过 `.git/info/exclude` 排除 `/dsh-stack/` 与 `/TODOs.md`，从而实现「上游零污染 + 自研栈有完整版本历史与回滚点」。

### 拉取上游更新后的标准校验流程

每次在上游仓库执行 `git pull` 后，在构建部署服务端或重打客户端之前，务必先执行一键兼容性巡检：

```bash
# 1. 在上游 deepseek-harness 根目录拉取最新代码（仅上游追踪文件变化）
git pull

# 2. 运行全量兼容性巡检（校验叠加层包名/子路径导出、Dockerfile、entrypoint、init-profile、服务端单测、Rust 单测与 Clippy、上游零污染）
bash dsh-stack/scripts/verify-upstream-compat.sh

# 如只需 1 秒快速静态 + 服务端检查：
bash dsh-stack/scripts/verify-upstream-compat.sh --fast
```

巡检通过后，再按需执行 `DSH_REMOTE_HOST=<your-server> bash dsh-stack/server/scripts/deploy-cu.sh` 构建并滚动更新服务端。

---

## 13. 启用 Forge PR / MR 审查中心与企业私有 HTTPS GitLab

服务端默认关闭 Forge 栈以保持精简；按需在 `/data/dsh-server/.env` 开启即可统一支持 **GitHub.com**、**GitHub Enterprise Server**、**GitLab.com** 与 **企业自部署 HTTPS GitLab**（含自定义端口 `host:port` 与多级嵌套子组 `group/subgroup/repo`）：

```bash
# 1. 在 /data/dsh-server/.env 追加（逗号分隔多个域名）
DSH_ENABLE_FORGE=1
DSH_FORGE_GITHUB_HOSTS=github.com
DSH_FORGE_GITLAB_HOSTS=gitlab.com,gitlab.internal.example

# 2. 若企业私有 GitLab 使用内部私有 CA 签发的 HTTPS 证书：
#    将根/中间 CA 证书（PEM 格式，.crt 或 .pem）放入持久化目录：
mkdir -p /data/dsh-server/data/certs
cp /path/to/enterprise-root-ca.crt /data/dsh-server/data/certs/
#    entrypoint.sh 启动时会自动与系统根证书合并为 $DSH_HOME/certs/combined-ca.crt，
#    并导出 SSL_CERT_FILE / GIT_SSL_CAINFO / NODE_EXTRA_CA_CERTS，同时对 glab / gh / git / Node 生效。

# 3. 重建或重启容器后，在容器内执行一次 CLI 登录（凭证持久化在 $DSH_HOME/gh 与 $DSH_HOME/glab）：
docker exec -it dsh-server gh auth login
docker exec -it dsh-server glab auth login --hostname gitlab.internal.example
```

> 启用后无需重启容器，也可直接在客户端「文件 → PR / MR → 宿主机与登录」面板中添加或移除私有 GitLab / GHES 域名（底层调用 `settings/mutate` 热更新 `forge-gitlab` / `forge-github` 配置）并实时探测 CLI 登录状态。

---

## 14. 远端交互终端 Zsh + Starship 持久化与配置同步

镜像默认通过 `ARG INSTALL_ZSH_STARSHIP=1` 预装 `zsh`、`zsh-autosuggestions`、`zsh-syntax-highlighting` 与静态 `starship` 二进制，`docker-compose.yml` 与 `entrypoint.sh` 自动持久化 `ZDOTDIR=/var/lib/dsh/shell`、`STARSHIP_CONFIG=/var/lib/dsh/shell/starship.toml`、`COLORTERM=truecolor` 并将默认交互 Shell 切为 `zsh`（不覆盖已有用户配置，同时保留 `bash` 可选）。

将你本机的 `~/.config/starship.toml`（以及可选的 Linux 兼容 `.zshrc.local` 片段）一键同步到远端持久目录（免重启容器、且个人 dotfiles 不入 Git）：

```bash
# 预览同步路径（不传输）
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/sync-shell-config.sh --dry-run

# 同步本机 ~/.config/starship.toml 到远端 /data/dsh-server/data/shell/starship.toml（权限 0600）
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/sync-shell-config.sh

# 如需附带 Linux 兼容别名/环境变量片段：
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/sync-shell-config.sh \
  --starship ~/.config/starship.toml \
  --zshrc-local ~/path/to/zshrc.linux
```

> 默认引导 `.zshrc` 内置 `chpwd` `OSC 7` 目录上报钩子，在远端终端内 `cd` 后客户端标题栏与外部终端跳转目录会自动同步更新。

---

## 15. 本机回环 Agent 节点（仅 `127.0.0.1`，可选）

若希望 AI Agent 在本机直接读写、编译与测试 macOS 本地项目（同时保留云端 24×7 服务器处理后台长任务与手机端访问），可使用 `dsh-stack/server/scripts/local-agent.sh` 启动一个严格仅绑定 `127.0.0.1` 的本机 `dsh-api-server` 实例（数据与 0600 独立 Token 隔离保存在 `~/.local/share/dsh-local-agent/`）：

```bash
# 查看当前状态（JSON 输出，永不打印明文 Token）
bash dsh-stack/server/scripts/local-agent.sh status

# 启动仅监听 127.0.0.1:23081 的本机 Agent 节点（首次运行自动生成 64 位随机 Token）
bash dsh-stack/server/scripts/local-agent.sh start --workspace "$HOME"

# 查看最近日志 / 停止节点
bash dsh-stack/server/scripts/local-agent.sh logs
bash dsh-stack/server/scripts/local-agent.sh stop
```

桌面端在「服务器」页顶部「本机 Agent 节点（仅 `127.0.0.1`）」卡片中支持一键启动、自动写入 `bypass_proxy = true` 的回环节点配置并直接切换连接。

---

## 16. 启用双向 IM 机器人、实验能力套件与 SSH 远程执行主机

以下三类纯 Host 能力叠加层默认均为关闭态，可在 `/data/dsh-server/.env` 中按需独立开启（均不加载任何浏览器 `./client` 前端模块）：

```bash
# 1. 双向 IM 机器人（飞书/Lark 扫码或凭证接入、可选 QQ 官方机器人，暴露 imConnector/*）
DSH_ENABLE_IM=1
DSH_IM_ENABLE_QQ=0

# 2. 纯 Host 实验能力套件（session-auto-resume 崩溃恢复、session-search 历史搜索、
#    ralph-bundle 循环委托、auto-review 二次审查、cot-translation 思考翻译、timeline 任务树）
DSH_ENABLE_EXPERIMENTAL=1
# 可选：仅在配置了对应 hooks.json 路径时自动激活 Claude Code / Codex Hook 桥接
# DSH_CLAUDE_HOOKS_CONFIG=/var/lib/dsh/hooks/claude-hooks.json
# DSH_CODEX_HOOKS_CONFIG=/var/lib/dsh/hooks/codex-hooks.json

# 3. 原生 SSH 远程执行主机（自动读取持久化 $DSH_HOME/ssh/config，暴露 execHostOption/*）
DSH_ENABLE_EXEC_HOST=1
# 可选：限制允许暴露给会话的 SSH Host 别名白名单（逗号分隔；留空表示发现全部具体别名）
# DSH_EXEC_HOST_ALLOWLIST=build-box,gpu-node
```

> 启用后重启容器即可生效；客户端会自动探测服务端是否开启对应能力，未开启时 UI 入口自动隐藏，不产生报错。

---

## 17. 会话接力（`session-handoff`）与 Mac 远程控制桥接（`desktop-bridge`）

`api-server.patch.yml` 默认挂载两项零第三方依赖纯 Host 协同插件（与 `dsh-stack/server/profile` 只读挂载热重载，免重建基础 Docker 镜像）：

1. **会话接力与 60s 单次扫码配对（`session-handoff`）**：
   - 在 `static-token-auth` 鉴权栅栏下提供 `POST /api/handoff/publish`、`GET /api/handoff/active`、`DELETE /api/handoff/:id` 与 `POST /api/handoff/pair-code`；
   - 匿名端点 `POST /api/handoff/redeem` 施加 IP 滑动窗口限流（10 次/分钟）、SHA-256 恒定时间比对与严格单次消费，成功后签发独立可吊销设备 Token（`pair-*`）并以 `0600` 原子写入 `auth-tokens.json`（仅存 SHA-256 摘要，`static-token-auth` 自动热重载，支持随时通过 `manage-tokens.sh revoke` 吊销）；
   - 发布接力时自动发出 `dsh-handoff/published` 通知事件，可经 `notification-relay` 同步推送至 Bark / 飞书 / Telegram / Web Push。
2. **出站 WSS 桌面远程控制桥接（`desktop-bridge`）**：
   - 受 `DSH_ENABLE_BRIDGE` 环境变量控制（`docker-compose.yml` 默认 `1`；设 `DSH_ENABLE_BRIDGE=0` 可彻底关闭所有 `/api/bridge/*` 路由）；
   - Mac 端 `Local Agent` 始终严格绑定 `127.0.0.1:23081`，仅在显式开启远程控制时运行出站守护脚本 `desktop-bridge-agent.mjs` 主动连入 `wss://<your-domain>/api/bridge/agent`（无需 Mac 公网 IP、不占 iOS VPN 槽位，零代理冲突）：

```bash
# 查看桥接与本机 Agent 状态（JSON 输出，永不泄露 Token）
bash dsh-stack/server/scripts/local-agent.sh bridge-status

# 开启 Mac 远程控制桥接（Token 严格通过环境变量传递，绝不出现在命令行 argv；
# 默认 4 小时自动过期断开，可选 --caffeinate 仅防空闲休眠不影响锁屏）
DSH_BRIDGE_TOKEN="<relay-bearer-token>" \
  bash dsh-stack/server/scripts/local-agent.sh bridge-start \
    --relay-url https://dsh.example.com \
    --node-name "My Mac" \
    --ttl-seconds 14400 \
    --caffeinate

# 手动断开桥接（停止 Local Agent 或退出 DSH Desktop 也会自动断开）
bash dsh-stack/server/scripts/local-agent.sh bridge-stop
```

> 安全约束：桥接代理转发至本机 Agent 时强制剥离客户端 `Authorization` / `Cookie` / `Host` 头并拦截 `..` 路径穿越；本机守护进程仅允许访问 `127.0.0.1` / `localhost` / `[::1]`，拒绝一切非回环目标地址。
