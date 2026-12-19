# DSH Desktop 多端构建与运行指南（Desktop / TUI / iOS / Android / Web PWA）

> 本文档覆盖 `dsh-stack/client/apps/dsh-app`（Dioxus 0.7 + `dioxus-shadcn` 0.9）与 `dsh-stack/client/crates/dsh-tui`（纯终端 CLI / TUI）在桌面端、终端、移动端与同源 Web PWA 全端的构建、运行与发布流程。所有客户端均可直连自托管 HTTPS 站点（如 `https://dsh.example.com` / `wss://dsh.example.com/api/remote.mux`）或 SSH 隧道。

---

## 1. 桌面端（macOS Desktop）

### 1.1 正式打包（`.app` 与 `.dmg`）

```bash
# 编译 Tailwind CSS -> 生成/校验图标 -> Release 打包 DSH Desktop.app 与 .dmg（含 ad-hoc 签名校验）
bash dsh-stack/client/scripts/bundle-macos.sh

# 打包并直接安装到 /Applications/DSH Desktop.app（可选加 --open 自动启动）
bash dsh-stack/client/scripts/bundle-macos.sh --install --open

# 可选：为本机创建固定自签名代码签名证书（DSH Desktop Local Dev），
# 使开启 macOS Keychain 后重复重建不再反复弹出钥匙串授权提示；bundle-macos.sh 会自动识别
bash dsh-stack/client/scripts/setup-local-codesign.sh --check
bash dsh-stack/client/scripts/setup-local-codesign.sh --create

# 可选：使用 Apple Developer ID 正式签名并公证（未提供证书参数时优先本地固定证书，否则回退 ad-hoc 签名）
bash dsh-stack/client/scripts/bundle-macos.sh \
  --sign-identity "Developer ID Application: Your Name (TEAMID)" \
  --notarize --notary-profile "AC_NOTARY_PROFILE"

# 如修改了 assets/icons/dsh-desktop.svg，重新生成 .icns / PNG / favicon.ico
bash dsh-stack/client/scripts/generate-icons.sh
```

打包输出位于 `dsh-stack/client/dist/macos/`：
- `DSH Desktop.app`（Apple Silicon 原生 Release 包，含 Retina `app-icon.icns`、`dev.dshstack.desktop` Bundle ID、签名校验通过）
- `DSH-Desktop-0.1.0-arm64.dmg`（带 `/Applications` 软链的压缩安装镜像）

首次双击打开 `DSH Desktop.app` 后，在「服务器」页填入你的服务端地址与 `DSH_API_TOKEN` 并点击保存连接（以 `0600` 权限原子落盘至 `~/.config/dsh-client/hosts.json`，同时持久化浅/深色主题偏好），后续启动自动直连并直接进入「会话」页。

### 1.2 开发态快速运行

```bash
# 直连公网 HTTPS（设置你的 SSH 主机与公网地址；自动遵循系统代理与 scutil --proxy）
DSH_REMOTE_HOST=<ssh-host> DSH_DEFAULT_BASE_URL=https://dsh.example.com \
  bash dsh-stack/client/scripts/run-desktop-cu.sh

# 离线/免公网回退通道（自动拉起 ssh -L 23080 隧道并绕过代理）
DSH_REMOTE_HOST=<ssh-host> bash dsh-stack/client/scripts/run-desktop-cu.sh --tunnel
```

核心桌面与工作台能力：
- **原生 macOS 窗口、透明一体化标题栏、菜单栏、常驻托盘与 Dock 集成**：采用 macOS `fullsize_content_view` 透明一体化标题栏（红黄绿灯无缝融入侧边栏顶栏，主顶栏支持拖拽移动与双击最大化，全屏自动收起留白）、自动记忆与恢复窗口尺寸/位置（默认 1360×860、最小 900×600）；完整 AppKit 原生菜单栏与 18×18 模板托盘图标支持中/英双语运行时即时切换；关闭主窗驻留托盘（`minimize_to_tray`）即时生效（免重启），点击 Dock 图标（`Event::Reopen`）或托盘菜单一键唤起主窗并触发前台重连；待审批/提问实时同步原生 Dock 角标（`set_badge_label`）与后台弹跳提醒（`request_user_attention`）；支持可选 macOS Keychain（`dev.dshstack.desktop`）与本地固定自签名证书（`setup-local-codesign.sh`），Markdown 外部链接自动交由系统默认浏览器打开，导出/下载后支持一键「在访达中显示」。
- **可折叠图标侧边栏、可拖拽三栏布局与快捷键**：左侧导航栏支持 `☰` / `⌘B` 折叠为 `w-14` SVG 图标栏并持久化；桌面端会话栏 / 对话主区 / 右侧工作台支持 `ResizableHandle` 平滑拖拽调宽并持久化至 `hosts.json`，会话顶栏低频操作收纳进 `更多 ▾` 溢出菜单；`⌘K` 即时跨会话全文搜索、`⌘/` 打开双语快捷键速查、`⌘N` 新建会话、`⌘1`~`⌘7` / `⌘,` 切换页面、`⇧⌘T` 切换主题、`⌘R` 刷新远端状态。
- **智能滚底、独立会话草稿、可配发送键与流式性能**：基于 Dioxus 0.7 原生 `MountedData` 实现智能滚底跟随、上滑暂停 + 悬浮「回到底部」按钮以及大纲跳转精准滚入视野；草稿按 `session_id` 独立隔离（切换会话不串草稿，Rewind 精准回填新会话）；支持在输入栏底部一键切换 `Ctrl/⌘+Enter` 或 `Enter` 发送（内置 `is_composing()` 中文输入法保护）与运行中 `Esc` 快捷中止；流式 `StreamingDraft` 独立信号隔离在叶子组件渲染，避免逐 Token 克隆全量历史消息。
- **会话、多附件上传、大纲统计与多代理协作**：工作区重命名/移除、跨会话全文搜索（含命中 `snippet` 片段）、置顶/归档/分叉（Fork）、回合大纲与整会话统计抽屉（`turnOutline` + `sessionStats`）、Markdown 与 ZIP 导出、多文件拖拽与剪贴板截图粘贴上传（单文件 20 MiB / 队列 12 项、缩略图预览与失败保留字节一键重试）、模型/Preset/权限预设切换、待发消息队列编辑/插队/取消、`/` 与 `@` 内联补全、用户消息凭证密文遮挡、改动文件 Diff 与交付物卡片、Plan Mode 与 Goal 面板、消息赞踩反馈、Subagent 子代理树与独立查看器、Agent Teams 共享任务看板和 Workflow 折叠卡片。
- **代码高亮、右侧多标签工作台与「文件」快捷操作**：内置零外部重依赖纯 Rust 词法语法高亮（Rust/TS/JS/Python/JSON/YAML/TOML/Bash/Diff/SQL，零 `innerHTML`/`eval`），右侧多标签工作台支持带行号代码高亮、RFC 4180 CSV/TSV 表格、JSON 递归折叠树、Markdown 渲染/源码切换、10 MiB 只读 PDF 内嵌预览、二进制图片预览与统一 Diff 查看；独立「文件」页支持语法高亮预览、复制相对路径、一键插入 `@path` 到当前会话并跳转对话，以及下载到本地（支持访达定位）。
- **交互式 ANSI 彩色虚拟终端与后台任务**：内置纯 Rust 零 `eval` 的 VT100/ANSI 虚拟终端引擎（支持 ANSI 16/256/24-bit 真彩色、光标定位与 `\r` 原地刷新、DEC 备用屏幕、实时按键转发 `Ctrl+C`/Tab/方向键、自动滚底、一键「适配窗口」行列估算与 `TerminalInput::Resize` 同步、以及 `⌘V` / 粘贴按钮直写 PTY）与后台任务实时输出（`job/{list,follow,kill}`）。
- **自动化定时任务中心（`⌘4`）**：集中管理服务端 Cron / 每日 / 每周 / 周期 / 延迟 / 定点定时任务，支持创建/编辑、暂停/恢复/删除/清理失活、立即运行（`schedule/run`）与历史投递记录查看，并在会话列表展示定时任务标记。
- **扩展中心与可视化设置**：支持 Bundle 与单插件精细开关、插件市场发现/详情/一键安装、Skill 与 MCP 监控；设置页提供「模型与供应商」「常用运行时表单（Shell 沙箱、Agent Loop、Web Search、Subagent、Session Log，含 `expectedRevision` 乐观锁冲突自动刷新）」「凭证管理（64 引用分批读写、永不明文回显）」「高级 JSON 命名空间」「通知与推送（多通道 Webhook 配置/测试 + 浏览器 Web Push 零 `eval` `PushManager` 订阅）」五栏体验，全端 100% 中/英双语一致（带自动化英文 SSR 零中文泄漏门禁）并内置语言切换卡片。

---

## 2. iOS（Simulator 与真机）

### 2.1 iOS Simulator 一键构建与运行

```bash
# 编译 Tailwind CSS -> dx build --ios -> 启动模拟器 -> 安装并连接指定服务端
DSH_REMOTE_HOST=<ssh-host> DSH_DEFAULT_BASE_URL=https://dsh.example.com \
  bash dsh-stack/client/scripts/run-ios-sim.sh

# 仅重装启动（跳过重新编译）
bash dsh-stack/client/scripts/run-ios-sim.sh --skip-build

# 无头截屏验证
bash dsh-stack/client/scripts/run-ios-sim.sh --screenshot /tmp/dsh-ios.png
```

关键适配说明：
- **沙盒持久化路径**：`target_os = "ios"` 下 Host 配置文件写入 `$HOME/Library/Application Support/dsh-client/hosts.json`（`0600` 原子替换）。
- **安全区布局**：根布局使用 `viewport-fit=cover`、`100dvh` 与 `env(safe-area-inset-*)`。
- **iOS 27 Scene 生命周期桥接**：`apps/dsh-app/src/ios_scene.rs` 与 `Dioxus.toml` `[ios.raw]` 声明 `UIApplicationSceneManifest` + `DshSceneDelegate`，解决 `tao 0.34` 在 iOS 27 SDK 下缺少 Scene 声明的限制，并自动将 `TaoUIWindow`/`WKWebView` 绑定并拉满 `UIWindowScene.coordinateSpace.bounds`。
- **代理转发**：在开启本地代理的 Mac 上运行模拟器时，`run-ios-sim.sh` 自动将宿主机 `scutil --proxy` 代理透传为 `SIMCTL_CHILD_HTTPS_PROXY`；真机走 Wi-Fi / 蜂窝网络直连 HTTPS 服务端无需代理。

### 2.2 iOS 真机签名与安装（`run-ios-device.sh`）

已提供真机检测、Wildcard/精确描述文件自动匹配、Entitlements 展开、iOS AppIcon 编译与 `devicectl` 安装脚本 `dsh-stack/client/scripts/run-ios-device.sh`：

```bash
# 1. 检测 Xcode / devicectl / Rust aarch64-apple-ios / 已配对物理 iPhone / 匹配证书与未过期描述文件
bash dsh-stack/client/scripts/run-ios-device.sh --check-only

# 2. 仅编译并签名 arm64 真机包（不自动安装）
bash dsh-stack/client/scripts/run-ios-device.sh --build-only

# 3. 一键编译、自动匹配未过期描述文件（优先精确 Bundle ID，自动回退包含当前设备 UDID 的 Wildcard）、
#    按证书 SHA-1 精准签名并安装启动（可按需自定义主屏名称与 Bundle ID）
bash dsh-stack/client/scripts/run-ios-device.sh
bash dsh-stack/client/scripts/run-ios-device.sh --display-name "DSH" --bundle-id dev.dshstack.desktop

# 4. 如需手动指定描述文件或仅改名重签安装（跳过重新编译 Rust）
bash dsh-stack/client/scripts/run-ios-device.sh \
  --skip-build \
  --display-name "DSH" \
  --provisioning-profile ~/Downloads/dsh-desktop.mobileprovision
```

真机打包细节说明：
- **Wildcard 自动匹配与 Entitlements 展开**：脚本自动过滤已过期描述文件，优先匹配精确 Bundle ID、其次匹配前缀/全通配符（`<TeamID>.*`）且覆盖当前物理设备 UDID 的描述文件，并按 `DeveloperCertificates` SHA-1 指纹与 Keychain 开发证书精准配对；签名时自动把 `application-identifier` 与 `keychain-access-groups` 中的 `<TeamID>.*` 展开为 `<TeamID>.<BundleID>`，避免真机 `installd` 报 `InvalidEntitlements`。
- **iOS 全出血图标与 `Info.plist` 规范化**：自动将 SVG 图标去透明边距渲染为不透明 1024×1024 PNG，经 `xcrun actool` 编译为 `Assets.car` 并合并 `CFBundleIcons`，同时补齐 `CFBundleDisplayName`、`UILaunchScreen`、`CFBundleSupportedPlatforms`（`iPhoneOS`）、`CFBundleURLTypes`（注册 `dsh://` 配对深链，由 `ios_scene.rs` `scene:openURLContexts:` 与冷启动 `URLContexts` 接管）及 iOS 27 `DshSceneDelegate` 声明。

> 免证书日常替代方案：在 iPhone Safari 打开你的 DSH Server HTTPS 站点（如 `https://dsh.example.com`）→ 分享 → 「添加到主屏幕」，即可作为全屏独立 PWA 使用，同样享有 `< 768px` 底部安全区导航栏、44px 触控弹窗与 iOS 16.4+ 标准 Web Push 推送通知。

---

## 3. Android 打包前置、脚本与前后台快速重连

已提供自动化构建脚本 `dsh-stack/client/scripts/build-android.sh`（自动探测 `ANDROID_HOME` / `ANDROID_NDK_HOME` / `JAVA_HOME`、`rustup target aarch64-linux-android`、`dx` CLI 与系统代理 `GRADLE_OPTS`，并调用 `dx bundle --android --package-types apk` 输出至 `dsh-stack/client/dist/android/DSH-Desktop-<mode>-arm64.apk`）：

```bash
# 1. 环境前置自检（无需实际编译；自动识别 ~/Library/Android/jdk 下的 Temurin JDK 17 与 SDK/NDK）
bash dsh-stack/client/scripts/build-android.sh --check-only

# 2. 若需从零准备轻量命令行环境（无需安装完整 Android Studio）：
#    - 安装 Eclipse Temurin JDK 17 至 ~/Library/Android/jdk/
#    - 解压 Android Command-Line Tools 至 ~/Library/Android/sdk/cmdline-tools/latest/
#    - 执行 sdkmanager "platform-tools" "platforms;android-35" "build-tools;35.0.0" "ndk;27.2.12479018"

# 3. 一键构建 Arm64 Release APK（可选 --install 直接通过 adb 安装到真机/模拟器）
bash dsh-stack/client/scripts/build-android.sh --release
bash dsh-stack/client/scripts/build-android.sh --release --install
```

### 3.1 弱网与前后台切换快速重连机制

- **退避立即打断与重置**：`dsh-client-rs` 的 `MuxActor::wait_backoff` 在收到 `ReconnectNow` 时立即唤醒并重置指数退避计数 `attempt = 0`，避免切回前台后继续苦等长退避窗口。
- **全端前台恢复探活**：`DshClient::resume_foreground` 在以下事件触发时立即探活 `/healthz` 并在必要时重建 `/api/remote.mux`：
  - **iOS**：`DshSceneDelegate::sceneDidBecomeActive:` 广播前台恢复事件；
  - **Web / PWA**：纯 `web-sys` 监听 `document` `visibilitychange` (`visible`) 与 `window` `online` 事件（零 `eval`）；
  - **macOS Desktop**：窗口从后台/休眠恢复聚焦（`WindowEvent::Focused(true)`）。

---

## 4. 同域名 Web (WASM) 与可安装 PWA 托管（`https://dsh.example.com/`）

Web PWA 静态产物直接由 `dsh-server`（前接 Caddy / Nginx / Pingora 等 TLS 反向代理）同源托管，无需额外维护独立前端 Nginx，且完全避开跨域与 `Origin` 限制。

### 4.1 架构与安全鉴权机制

1. **静态 SPA 与 PWA 托管（`api-server-runtime`）**：
   - 当环境变量 `DSH_WEB_DIST_DIR=/var/lib/dsh-web` 存在且包含 `index.html` 时，`dsh-server` 占用 `webServer.registerFallback` 提供静态文件（含 `application/wasm`、`application/manifest+json` MIME、`/assets/*` 长期不可变缓存、`index.html` / `manifest.webmanifest` / `sw.js` `no-cache`、`Service-Worker-Allowed: /`、`X-Frame-Options: DENY`、`X-Content-Type-Options: nosniff`）。
   - `manifest.webmanifest`（`display: standalone` + 192/512/SVG 图标）与 `sw.js` 支持 iOS Safari「添加到主屏幕」与 Android Chrome 安装为全屏独立 App；`sw.js` 严格放行 `/api/*`、`/auth/*`、`/healthz` 及所有非 GET / Upgrade 请求。
   - `/api/*`、`/auth/*` 与 `/healthz` 精确路由优先级高于静态 Fallback，且未知 `/api/*` 与缺失静态后缀文件严格返回 `401`/`404`。
2. **浏览器设备绑定 `HttpOnly` 会话鉴权（`static-token-auth`）**：
   - 用户在站点首页粘贴一次主 Token 或单设备 Token（可通过 `manage-tokens.sh add "iPhone PWA"` 签发）→ 前端调用 `POST /auth/session` → 服务端常量时间校验后签发 `dsh_session=<tokenId>.<hmac>; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000; Secure`（Cookie 内不存放原始 Token，吊销该设备后 Cookie 同步立即失效）。
   - 后续所有同源 `fetch("/api/*")` 与 `new WebSocket("wss://dsh.example.com/api/remote.mux")` 由浏览器自动携带该 Cookie，并与原生 Bearer 客户端共享同一 `owner` `PeerScope`。
   - 刷新页面时前端自动探测 `GET /auth/status`，若已认证则无缝恢复连接；点击「退出登录」调用 `POST /auth/logout` 立即失效 Cookie。

### 4.2 构建与发布

```bash
# 默认：打包 Web WASM + PWA 资源并同步服务端插件（通过 profile 只读挂载秒级重启，免重建镜像）
DSH_REMOTE_HOST=<ssh-host> bash dsh-stack/client/scripts/deploy-web-cu.sh

# 仅更新前端 WASM/PWA 静态包（不重启 dsh-server）
DSH_REMOTE_HOST=<ssh-host> bash dsh-stack/client/scripts/deploy-web-cu.sh --skip-server-sync

# 若同时改动了上游 Node 源码，追加 --rebuild-image 重建 Docker 镜像
DSH_REMOTE_HOST=<ssh-host> bash dsh-stack/client/scripts/deploy-web-cu.sh --rebuild-image
```

---

## 5. 纯终端 CLI / TUI 客户端（`dsh-tui`）

`dsh-stack/client/crates/dsh-tui` 基于 `dsh-client-rs` + `ratatui` + `crossterm`，100% 复用 `~/.config/dsh-client/hosts.json`（含 macOS Keychain 读取与代理策略），适合 SSH 终端、tmux 与 CI 自动化脚本使用。

```bash
# Release 编译
cargo build --manifest-path dsh-stack/client/Cargo.toml -p dsh-tui --release --offline

# 常用无头 CLI 子命令（默认读取 ~/.config/dsh-client/hosts.json 中当前活跃主机，或传 --url/--token）
dsh-tui health
dsh-tui sessions --limit 10
dsh-tui search "关键词"
dsh-tui ask "列出当前工作区文件并做一句话总结"
dsh-tui export <session-id> --format markdown --out session.md

# 无参数启动全屏交互式 TUI（会话切换、流式对话、工具审批 [y]/[n] 弹窗、q/Ctrl+C 干净恢复终端）
dsh-tui
```

---

## 6. 客户端核心交互能力（Desktop / Web PWA / Mobile 共享）

- **工作区与扩展闭环**：目录浏览与远端建目录（`directoryPicker/createDirectory`）、受控 Git 仓库克隆（`POST /api/workspace.clone`）、MCP Server 可视化增删改/启停表单与插件市场检索。
- **高频对话控制**：LLM 自动会话标题实时同步、按消息回退重发（Rewind）、右侧工作台独立支线问答（Sidechat，空支线关闭自动归档）、Git Worktree 分支与隔离状态徽章。
- **渲染与长会话性能**：纯 Rust 零 `eval` / 零 `innerHTML` 的 GFM Markdown、语法高亮、LaTeX → MathML 数学公式、Mermaid 结构化图表与源码切换、一键复制原始 Markdown、图片全屏灯箱放大及超长会话分段窗口渲染（默认 80 条按需展开 + 大纲跳转自动扩窗）。
- **只读运维与工作站能力面板**：「服务器」页连接后自动展示 `GET /api/ops/status` 磁盘使用率、最近备份 SHA-256 状态、脱敏设备 Token 列表、近期认证审计摘要与云端工作站能力徽章（Rust/TS/Python LSP、Chromium、IM、工具链；所有凭证写操作严格保持 SSH-only）。
- **移动端小屏能力分层与体验瘦身（`platform.rs`，`< 768px` / Mobile）**：
  - 底部固定安全区 5 Tab 导航调整为 **会话 | 文件 | 任务 | 节点 | 设置**（≥52px 触控高度、待审批数字角标、连接状态点）；
  - 移动端默认隐藏不适合手机手敲的交互式 Docker PTY（Desktop 与宽屏 Web 全功能终端不受影响），在「任务」页统一整合自动化定时任务（Schedules）与只读后台任务监控（Jobs 日志流 / 一键强杀），日常命令执行直接交给 Agent 代劳；
  - 移动端「文件 / Git / PR」聚焦只读竖屏文档/Markdown/PDF 阅读与单栏 Unified Diff 审阅（关闭本机写编辑、拖拽与双分栏对照）；「设置」主屏直出「外观主题 / 界面语言 / 发送快捷键 / 消息与机器人」，将供应商底层参数与原始 JSON 命名空间折叠至「高级设置（建议桌面端操作）」；
  - 表单 URL 与单行命令输入内置 `autocapitalize="none"` / `autocorrect="off"` / `spellcheck="false"`，避免 iOS 中文拼音 IME 吞字或抢光标；浏览器/PWA 端内置零 `eval` `PushManager` Web Push 订阅与 Service Worker 通知点击唤醒。
- **桌面端 ↔ 移动端无缝接力（`/handoff`）与远程操控 Mac（`/rc`）**：
  - **一键转到手机（`/handoff` / `/mobile`）**：桌面端对话输入框执行 `/handoff` 或点击顶栏「转到手机」按钮，即发布短 TTL 接力并展示 60 秒单次消费配对二维码（纯 Rust SVG）与 `dsh://pair?server=...&code=...&handoff=...` 复制链接（不含永久 Token）；已连同一云端节点的手机端无需扫码即可直接弹出顶部「桌面端发来会话 [一键接管]」横幅，新手机扫码或到「节点」页粘贴链接即可零手输配对并直达会话。
  - **远程操控 Mac 本机项目（`/rc [on|off|status]`）**：在桌面端「服务器 → 本机 Agent」卡片打开远程控制开关或在对话中输入 `/rc on`（可选勾选防空闲休眠 `caffeinate -i`，默认 4 小时自动断开，退出桌面端自动清理），Mac 主动建立加密出站 WSS 隧道至公网 `dsh-server`；手机端「节点」页与侧边栏自动发现在线桌面节点（`🖥 <Mac 名称> · 在线`），一键切入即可实时对话、审批本机工具调用与浏览 Mac 代码/Diff，随时点顶栏「云端」胶囊切回云端工作站；若在桌面端连着本机 Agent 执行 `/handoff`，手机接管时还会自动切入该 Mac 桥接节点并打开对应本机项目会话。
- **终端增强（主题 / Nerd Font / 全局保活本机 PTY / 底部快捷抽屉 / 外部原生终端）**：「终端与任务」页内置 9 套终端配色预设、CoreText Nerd Font 字体家族自动解析与字号/行高调节（持久化至 `hosts.json`），`VtScreen` 支持双宽 CJK/Emoji 与组合字符对齐、ITU 冒号 TrueColor、`CSI 6n`/`OSC 10/11` 自动应答、`OSC 7` 动态 `cd` 目录追踪、`DEC ?2004` 安全多行 Bracketed Paste、`onresize` 防抖自动 Fit，以及 60fps 合帧与 O(1) 记忆化回滚行渲染；macOS Desktop 本机 PTY 由全局 `AppState` 保活（切换页面或标签不断连），支持随时按 `⌃\``（或点击顶栏 `>_`）在底部展开/折叠「快捷本机终端抽屉」，并支持一键导入 iTerm2 / Terminal.app 配色字体及外跳直连。
- **Local-First 本地项目闭环与可选本机 Agent 节点**：桌面端「文件」页默认优先进入「本机项目 (Local)」（支持 `⌘O` 原生文件夹选择器与多项目切换，不强制连接远端服务器）：
  - **本地文件浏览与轻量编辑**：复用统一富预览引擎，支持 ≤1 MiB 文本文件内联编辑、`⌘S` 乐观锁原子保存与 2 秒磁盘外部变更刷新提示；
  - **本地 Git 拓扑与快捷操作**：查看多分支 SVG 提交图与双栏 Diff，支持逐文件/全部 Stage 与 Unstage、本地分支切换、Fetch、Pull（`--ff-only`）以及一键把当前 Diff 发给 AI 生成 Conventional Commit Message；
  - **本地 PR / MR 审查**：直调本机已登录的 `gh` / `glab` CLI（自动兼容 Homebrew PATH 与本机企业 VPN/代理/CA 证书），支持 GitHub / GHES / GitLab / 企业自托管 HTTPS GitLab 列表、详情、Diff、CI Checks 与引用到会话；
  - **可选本机 Agent 节点（`127.0.0.1`）**：「服务器」页提供一键启停/连接本机回环 `dsh-api-server`（由 `dsh-stack/server/scripts/local-agent.sh` 管理，仅监听 `127.0.0.1:23081` 且自动绕过系统代理），需要 AI 直接改写与测试本机项目时可一键切至本机节点，24×7 后台任务与手机端仍由云端节点承载。
  - **多格式轻量文档预览（Desktop + Web WASM 零服务端依赖）**：除 Markdown、代码、JSON、CSV 与 PDF（含版本/页数徽标与外部打开）外，新增双模式沙箱 HTML 预览（默认纯静态 `sandbox=""`，可选 `allow-scripts` 且严禁 `allow-same-origin`）、纯 Rust 多 Sheet 电子表格（`.xlsx`/`.xls`/`.xlsb`/`.ods`）以及零解压 `.docx` / `.pptx` / `.epub` 阅读视图。
  - **工作台拖拽、双分栏、引用与实验能力适配**：支持文件树/预览头纯 Dioxus 拖拽入对话、右侧工作台 Tab 拖拽排序与持久化双分栏对照、消息与代码块一键引用回复；设置页升级为统一「消息与机器人」工作台（纯 Rust SVG 扫码接入飞书/Lark 与 QQ 机器人）；服务端开启对应开关后自动展示「会话崩溃恢复卡片」「思考过程一键翻译」「SSH 远程执行主机选择」与 `timeline` 任务树，并内置工作台只读「原始事件检查器」。
