# DSH Stack

**English** | [简体中文](./README.zh-CN.md)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20%7C%201.88%2B-orange.svg)](https://www.rust-lang.org/)
[![Dioxus](https://img.shields.io/badge/Dioxus-0.7-0f766e.svg)](https://dioxuslabs.com/)
[![Node.js](https://img.shields.io/badge/Node.js-24%2B-339933.svg)](https://nodejs.org/)

Self-hosted headless API Server and cross-platform Rust clients (**macOS Desktop**, **Web PWA**, **iOS**, **Android**, and **Terminal CLI / TUI**) for [DeepSeek Harness (`dsh`)](https://github.com/deepseek-ai/deepseek-harness).

> Replace the heavy Electron + React desktop wrapper with a 24×7 Dockerized headless Linux Agent workstation and lightweight native clients built on **Dioxus 0.7** + [**dioxus-shadcn**](https://github.com/dioxuspress/dioxus-ui) — sharing one pure-Rust wire-protocol engine (`dsh-client-rs`) with zero Electron, zero `eval`, and 100% English / Simplified Chinese parity.

---

## Architecture

```mermaid
flowchart LR
  subgraph Clients["Cross-Platform Rust Clients (dsh-stack/client)"]
    Desktop["DSH Desktop\n(macOS .app / .dmg)"]
    PWA["Same-Origin Web PWA\n(WASM + Service Worker)"]
    Mobile["iOS & Android\n(Dioxus Mobile)"]
    TUI["dsh-tui\n(CLI & ratatui TUI)"]
  end

  Proxy["TLS Reverse Proxy\n(Caddy / Nginx / Pingora)\nor SSH Tunnel"]

  subgraph Server["Headless DSH API Server (Docker on Linux)"]
    Auth["static-token-auth\n(Multi-Device SHA-256 + HttpOnly Cookie)"]
    Gateway["Typert HTTP /api/*\n+ WS /api/remote.mux"]
    Core["DSH Cordis Host Core\n(Agent Loop, Sandbox, Sessions v4, MCP, Skills)"]
    Workstation["Cloud Workstation\n(Rust/TS/Python Toolchains, Host LSP, Headless Chromium)"]
    Relay["notification-relay\n(Feishu / Telegram / Bark / HMAC + RFC 8291 Web Push)"]
    Bridge["session-handoff & desktop-bridge\n(60s QR Pairing + Outbound WSS /rc Relay)"]
  end

  Desktop -->|Bearer + WSS| Proxy
  Desktop -.->|Outbound WSS /api/bridge/agent| Proxy
  PWA -->|Same-Origin Cookie + WSS| Proxy
  Mobile -->|Bearer + WSS + /api/bridge/mux| Proxy
  TUI -->|Bearer + WSS| Proxy
  Proxy --> Auth --> Gateway --> Core
  Core --- Workstation
  Core --> Relay
  Gateway --- Bridge
```

---

## Platform Matrix

| Target | Entry / Artifact | Key Capabilities |
| :--- | :--- | :--- |
| **Headless Server** | `server/Dockerfile` + `docker-compose.yml` | Clientless DSH Cordis Host (strips 60+ browser UI plugins), Linux `bubblewrap` + `Landlock` sandbox, Rust/TS/Python toolchains + Host LSP (`DSH_ENABLE_LSP=1`), persistent Zsh + Starship (`INSTALL_ZSH_STARSHIP=1`, `sync-shell-config.sh`), opt-in Playwright Chromium (`DSH_ENABLE_BROWSER=1`), opt-in Forge PR/MR Host (`DSH_ENABLE_FORGE=1`, `gh` + `glab` + enterprise CA bundle), read-only `/api/git/*`, opt-in Feishu/Lark & QQ two-way IM Host (`DSH_ENABLE_IM=1`, `imConnector/*`), opt-in pure-Host experimental suite (`DSH_ENABLE_EXPERIMENTAL=1`) & SSH remote execution hosts (`DSH_ENABLE_EXEC_HOST=1`), built-in `session-handoff` (60s single-use mobile pairing & zero-scan takeover) & `desktop-bridge` (`DSH_ENABLE_BRIDGE=1` outbound WSS Mac remote control relay), online SQLite backup & rollback |
| **macOS Desktop** | `DSH Desktop.app` & `.dmg` | Native fullsize unified titlebar, bilingual AppKit menu bar & tray icon, minimize-to-tray, Dock badge/bounce, optional macOS Keychain (`dev.dshstack.desktop`), resizable 3-pane workbench, `⌘K` command palette, Local-First project files/editing/Git/PR (`gh`/`glab`), globally persistent local PTY (`zsh`/Starship) + collapsible bottom Quick Terminal (`⌃\``), CoreText Nerd Font & iTerm2/Terminal.app sync, optional loopback Local Agent (`127.0.0.1`), `/handoff` mobile takeover & `/rc` outbound remote-control bridge (optional `caffeinate -i`) |
| **Web (WASM) PWA** | Same-origin hosted by `dsh-server` | `HttpOnly; SameSite=Strict; Secure` device-bound session cookies, installable standalone PWA (`manifest.webmanifest` + `sw.js`), zero-`eval` `web-sys` `PushManager` Web Push notifications, bridged desktop node discovery & control |
| **iOS** | Simulator (`run-ios-sim.sh`) & Physical (`run-ios-device.sh`) | Custom `DshSceneDelegate` bridge (including `dsh://` deep links & IME-safe inputs), mobile-slimmed 5-tab navigation (`Chat | Files | Tasks | Nodes | Settings`) hiding Docker PTY in favor of unified Tasks & Agent delegation, zero-scan `/handoff` banner + 60s QR/link pairing, one-tap Mac desktop remote control, foreground-resume fast reconnect, `xcrun devicectl` deployment |
| **Android** | Arm64 Release APK (`build-android.sh`) | Pure CLI toolchain (`cmdline-tools` + NDK 27 + Temurin JDK 17, no Android Studio required), unified bundle ID `dev.dshstack.desktop`, `adb install -r` support |
| **Terminal CLI / TUI** | `dsh-tui` | Shares `~/.config/dsh-client/hosts.json` + Keychain; headless commands (`health`, `sessions`, `search`, `ask`, `export`) and full-screen interactive `ratatui` TUI with live approval popups |

---

## Core Highlights

- **Full Official DSH Feature Parity (Zero Electron)**:
  - Multi-workspace & multi-session management, FTS5 cross-session search, pin/archive/fork, turn outline & session stats drawer, Markdown/ZIP export, rewind, sidechat, one-click message & code-block Quote replies, session auto-resume recovery banner (`sessionAutoResume/*`), one-click reasoning translation (`cotTranslation/*`), hierarchical `timeline` task-tree & stage report card, and a read-only Raw Event Inspector workbench tab.
  - Multi-file & clipboard screenshot drag/drop upload (up to 20 MiB/file), zero-`eval` internal drag-to-chat from file trees & preview headers (`@path` mentions or staged images), draggable workbench tab reordering + persistent 2-pane side-by-side comparison split, pending message queue (edit/steer/cancel), `/` slash & `@` file/session inline completion, secret redaction in user bubbles, unified diffs & deliverables cards, Plan Mode & Goal bar, Subagent tree, Agent Teams board, Workflow cards, and native SSH Remote Execution Host selection (`execHostOption/*`).
  - Pure-Rust zero-`eval` GFM Markdown & unified multi-format file preview (`FilePreviewPane`, Desktop + WASM): TOC outline, Preview/Split/Source modes, dual-mode sandboxed HTML preview (safe static `<iframe sandbox="" srcdoc>` by default + explicit `allow-scripts` toggle, never `allow-same-origin`), pure-Rust spreadsheets (`.xlsx`/`.xls`/`.xlsb`/`.ods` multi-sheet via `calamine`), zero-extract `.docx`/`.pptx`/`.epub` readers (`zip` + `roxmltree`), safe HTTPS & workspace-relative images, relative `.md` navigation, lexical syntax highlighting (16 languages), LaTeX-to-MathML math, structured Mermaid diagrams, CSV/TSV tables, collapsible JSON trees, and 10 MiB inline PDF preview with version/page badges & external open.
  - Unified **Messages & Bots** center combining outbound Webhook / Web Push notifications with live `imConnector/*` two-way Feishu/Lark & QQ bot management (pure-Rust SVG QR provisioning, credentials onboarding, user/chat allowlists, Agent Preset/Model/cwd bindings, and one-click readiness diagnostics).
  - Integrated Workspace Code Hub (**Files | Git | PR / MR**) with **Local-First & Remote Server** switching: browse/search/rich-preview & lightweight inline edit (`⌘S` with optimistic version lock, atomic write & disk change detection) for local Mac projects (`⌘O`), pure-Rust topological `<svg>` multi-branch commit graphs, Unified/Split diffs, local Git Stage/Unstage/branch switch/Fetch/Pull (`--ff-only`) & AI commit-message drafting, local `gh` / `glab` PR/MR review (inheriting local VPN/CA certs), plus opt-in server-side Forge PR/MR review for GitHub, GHES, GitLab.com, and self-managed HTTPS GitLab.
  - Interactive ANSI/VT100 24-bit TrueColor virtual terminal (`terminal/attach`) + globally persistent Desktop local PTY (`openpty` inheriting local `zsh` & Starship, surviving navigation/tab switches) + collapsible bottom Quick Local Terminal drawer (`⌃\``), `OSC 7` dynamic `cd` directory tracking, `DEC ?2004` bracketed paste, debounced `onresize` auto-Fit, 60fps frame coalescing & O(1) memoized scrollback rows, 9 built-in color palettes + CoreText Nerd Font resolution + one-click macOS iTerm2 / Terminal.app sync & `.itermcolors` import, one-click handoff to iTerm2 / Terminal.app, optional loopback-only Local Agent node (`127.0.0.1:23081`, `local-agent.sh`), background jobs (`job/follow`), Schedules (`schedule/*`), and Extensions hub.
  - **Desktop ↔ Mobile Capability Separation, `/handoff`, & Remote Mac Control (`/rc`)**:
    - Form-factor capability gating (`platform.rs`): Desktop keeps the full IDE workbench (interactive PTY, local editing, drag-and-drop split panes, raw settings), while Mobile trims down to a focused 5-tab navigation (`Chat | Files | Tasks | Nodes | Settings`), read-only single-column Unified Diff & portrait document viewing, unified Schedules + Background Jobs monitoring, and collapsed advanced settings.
    - Zero-typing pairing & session handoff (`session-handoff` + `/handoff`): Desktop publishes a short-TTL handoff and a 60-second single-use pairing code (no permanent token in QR/URL; redeems into a revocable per-device SHA-256 token via `dsh://pair?...` deep link or Nodes paste card), while already-connected phones get an instant zero-scan takeover banner.
    - Outbound WSS Remote Desktop Control (`desktop-bridge` + `/rc`): Mac `Local Agent` stays strictly loopback-bound (`127.0.0.1:23081`) and opens an authenticated outbound WSS tunnel (`desktop-bridge-agent.mjs`, default 4h TTL, optional `caffeinate -i`, auto-disconnect on app quit) to your `dsh-server` without exposing any public Mac IP or occupying the iOS VPN slot; phones discover online Mac nodes automatically and transparently proxy all 100+ HTTP RPCs & `/api/remote.mux` streams into your local Mac workspace.
- **Hardened Self-Hosting & Security**:
  - Container binds strictly to loopback (`127.0.0.1:23080->3080`) behind a Host/Origin trust fence (`DSH_TRUSTED_HOSTS`).
  - Per-device revocable tokens stored as SHA-256 digests only (`auth-tokens.json`), immediate single-device revocation (both Bearer and Web Cookie, zero restart), and redacted JSONL auth audit logs (`auth-audit.jsonl`).
  - Online SQLite backups via SQLite Online Backup API + `PRAGMA integrity_check` with dual-layer secret exclusion (`.env*`, SSH/TLS private keys).
  - Controlled repository cloning (`POST /api/workspace.clone`) confined to `/workspaces` with `core.hooksPath=/dev/null` and credential redaction.
  - Zero-dependency pure-Node RFC 8292 VAPID ES256 + RFC 8291 `aes128gcm` Web Push and SSRF-protected HTTPS Webhooks (Feishu, Telegram, Bark, Generic HMAC-SHA256).
- **100% Bilingual & Strict Quality Gates**:
  - Complete runtime `en-US` / `zh-CN` switching enforced by automated SSR zero-leaked-CJK checks.
  - Zero `.unwrap()` / `.expect()` in Rust production code; zero `eval` / `innerHTML` across Desktop and Web targets.

---

## Repository Layout

```text
dsh-stack/
├── README.md                       # English overview (this file)
├── README.zh-CN.md                 # 简体中文说明
├── LICENSE                         # MIT License
├── docs/
│   ├── architecture.md             # Server / Client boundary & architecture
│   ├── server-deployment.md        # Docker deployment, reverse proxy, backup & IM/LSP ops
│   ├── wire-protocol.md            # Complete DSH HTTP + WS Mux + extension protocol spec
│   └── mobile-and-web.md           # macOS, TUI, iOS, Android & Web PWA build guide
├── scripts/
│   └── verify-upstream-compat.{mjs,sh}  # Upstream deepseek-harness compatibility guard
├── server/                         # Headless API Server Docker stack & Host plugins
│   ├── Dockerfile                  # Multi-stage build + Rust/TS/Python toolchains + Chromium
│   ├── docker-compose.yml
│   ├── entrypoint.sh
│   ├── profile/
│   │   ├── api-server.patch.yml    # Core clientless Host overlay
│   │   ├── lsp.patch.yml           # Default Host LSP overlay (Rust / TS / Python)
│   │   ├── browser-use.patch.yml   # Opt-in Playwright MCP Chromium overlay
│   │   ├── forge.patch.yml         # Opt-in pure-Host Forge overlay (GitHub / GHES / self-managed GitLab)
│   │   ├── im-connector.patch.yml  # Opt-in Feishu/Lark, QQ & Telegram Host IM overlay (`imConnector/*`)
│   │   ├── experimental.patch.yml  # Opt-in pure-Host experimental suite (auto-resume, search, hooks, ralph, auto-review, CoT translation, timeline)
│   │   ├── exec-host.patch.yml     # Opt-in pure-Host SSH remote execution host overlay (`execHostOption/*`)
│   │   └── plugins/
│   │       ├── api-server-runtime/ # Same-origin PWA hosting, /api/git/*, /api/workspace.clone, /api/ops/status
│   │       ├── static-token-auth/  # Multi-device SHA-256 auth + HttpOnly Cookie + audit log
│   │       ├── notification-relay/ # Multi-channel Webhooks + pure-Node RFC 8291 Web Push
│   │       ├── session-handoff/    # Short-TTL /handoff signaling & 60s single-use pairing codes
│   │       └── desktop-bridge/     # Zero-dep RFC 6455 outbound WSS reverse relay (/api/bridge/*)
│   ├── scripts/                    # deploy-cu.sh, backup-cu.sh, manage-tokens.sh, configure-im.sh, sync-shell-config.sh, local-agent.sh, desktop-bridge-agent.mjs
│   └── tests/                      # Node built-in test suite (node --test)
└── client/                         # Rust Workspace (Edition 2024, MSRV 1.88)
    ├── crates/dsh-client-rs/       # Native + WASM Typert HTTP & WS Mux protocol library
    ├── crates/dsh-tui/             # Terminal CLI & interactive ratatui TUI
    ├── apps/dsh-app/               # Dioxus 0.7 + dioxus-shadcn cross-platform GUI
    └── scripts/                    # macOS, Web PWA, iOS, Android & live test scripts
```

---

## Quick Start

### 1. Deploy the Headless API Server (Docker on Linux)

Place `dsh-stack/` inside an upstream `deepseek-harness` checkout (ignored via `.git/info/exclude` to keep upstream history clean):

```bash
# 1. On your Linux server, initialize /data/dsh-server/.env (chmod 600)
#    DEEPSEEK_API_KEY=sk-...
#    DSH_API_TOKEN=$(openssl rand -hex 32)
#    DSH_TRUSTED_HOSTS=127.0.0.1:23080,localhost:23080,dsh.example.com

# 2. Deploy via SSH + rsync + Docker BuildKit
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/deploy-cu.sh

# 3. Fast profile/plugin reload without rebuilding the base image
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/deploy-cu.sh --no-build

# 4. Manage per-device revocable tokens & redacted audit logs
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/manage-tokens.sh add "MacBook Pro"
DSH_REMOTE_HOST=<your-ssh-host> bash dsh-stack/server/scripts/manage-tokens.sh audit --tail 20
```

Put any TLS reverse proxy (Caddy, Nginx, Pingora) in front of `127.0.0.1:23080` with `Host` forwarding and WebSocket Upgrade enabled, or use an SSH tunnel (`ssh -N -L 23080:127.0.0.1:23080 <your-ssh-host>`). See [docs/server-deployment.md](./docs/server-deployment.md) for full details.

### 2. Build & Run Clients

**Prerequisites**: Rust `1.88+`, `dioxus-cli` (`dx 0.7+`). Prebuilt Tailwind CSS (`app.generated.css`) is committed; if you edit styles, set `DIOXUS_UI_ROOT` to a local checkout of [`dioxuspress/dioxus-ui`](https://github.com/dioxuspress/dioxus-ui).

```bash
# Run unit + SSR + Clippy checks
cargo test --manifest-path client/Cargo.toml --workspace --lib --bins
cargo clippy --manifest-path client/Cargo.toml --workspace --lib --bins -- -D warnings

# macOS Desktop (.app + .dmg, optionally --install --open)
bash client/scripts/bundle-macos.sh --install --open

# Terminal CLI & interactive TUI
cargo build --manifest-path client/Cargo.toml -p dsh-tui --release
./target/release/dsh-tui --url https://dsh.example.com --token "$DSH_API_TOKEN" health
./target/release/dsh-tui

# Same-origin Web (WASM) PWA deployment
DSH_REMOTE_HOST=<your-ssh-host> bash client/scripts/deploy-web-cu.sh

# iOS Simulator / Physical Device
bash client/scripts/run-ios-sim.sh
bash client/scripts/run-ios-device.sh --check-only

# Android Arm64 Release APK (pure CLI SDK/NDK, no Android Studio needed)
bash client/scripts/build-android.sh --check-only
bash client/scripts/build-android.sh --release
```

### 3. Upstream Compatibility Verification

After pulling updates in the parent `deepseek-harness` repository, run the automated compatibility guard before redeploying:

```bash
bash dsh-stack/scripts/verify-upstream-compat.sh
# Or 1-second static + server-only check:
bash dsh-stack/scripts/verify-upstream-compat.sh --fast
```

---

## Documentation

- [Architecture Overview](./docs/architecture.md)
- [Server Deployment & Operations Guide](./docs/server-deployment.md)
- [DSH Typert Wire Protocol Specification](./docs/wire-protocol.md)
- [Multi-Platform Client Build & Release Guide](./docs/mobile-and-web.md)

## Acknowledgements

- Built on top of [DeepSeek Harness (`dsh`)](https://github.com/deepseek-ai/deepseek-harness)
- UI primitives & design tokens powered by [Dioxus 0.7](https://dioxuslabs.com/) and [dioxus-shadcn (`dioxuspress/dioxus-ui`)](https://github.com/dioxuspress/dioxus-ui)

## License

[MIT](./LICENSE)
