# syntax=docker/dockerfile:1.7
# Multi-stage build for clientless DeepSeek Harness API Server (linux/amd64).
# Compiles native/system (flock + static musl landlock-run) and Host/API runtime
# artifacts only, skipping apps/web frontend and Electron Desktop builds.

FROM node:24-bookworm-slim AS builder

ENV CI=true \
    ELECTRON_SKIP_BINARY_DOWNLOAD=1 \
    PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 \
    NODE_OPTIONS="--max-old-space-size=3072" \
    PNPM_HOME="/pnpm" \
    PATH="/pnpm:$PATH"

RUN apt-get update \
  && apt-get install -y --no-install-recommends \
    ca-certificates \
    git \
    build-essential \
    musl-tools \
    python3 \
  && rm -rf /var/lib/apt/lists/* \
  && npm install -g pnpm@11.28.5

WORKDIR /app

COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig*.json tsdown.config.ts ./
COPY patches ./patches
COPY scripts ./scripts
COPY vendor ./vendor
COPY native ./native
COPY packages ./packages
COPY apps ./apps
COPY website ./website
COPY benchmarks ./benchmarks
COPY python ./python

RUN --mount=type=cache,id=dsh-pnpm-store,target=/root/.local/share/pnpm/store \
    pnpm install --frozen-lockfile

# Build linux-x64 native system artifacts (glibc/musl flock + static landlock-run)
RUN pnpm exec tsx native/system/scripts/build.ts

# Compile Typert declarations, Host TypeScript projects, and Host tsdown bundles
RUN pnpm exec tsx scripts/compile-referenced-projects.ts host-libraries

# Emit Node-side lib/index.js for the 4 dual-face server packages without hostPhase: true
RUN pnpm --filter @deepseek-ai/dsh-typert-registry exec tsdown --config-loader native \
  && pnpm --filter @deepseek-ai/dsh-api-gateway exec tsdown --config-loader native \
  && pnpm --filter @deepseek-ai/dsh-client-connection exec tsdown --config-loader native \
  && pnpm --filter @deepseek-ai/dsh-client-file-upload exec tsdown --config-loader native

# Trim build-only source trees and incremental caches before copying to runtime
RUN rm -rf \
    apps/desktop/src apps/desktop/resources apps/desktop/scripts \
    apps/web/src apps/web/public \
    website benchmarks python docs snapshots \
  && find /app -name '*.tsbuildinfo' -delete

FROM node:24-bookworm-slim AS runtime

ARG INSTALL_RUST_TOOLCHAIN=1
ARG INSTALL_PLAYWRIGHT_BROWSER=1
ARG INSTALL_FORGE_CLIS=1
ARG INSTALL_ZSH_STARSHIP=1
ARG GH_VERSION=2.99.0
ARG GLAB_VERSION=1.122.0
ARG STARSHIP_VERSION=1.28.0
ARG EZA_VERSION=0.23.5

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH="/usr/local/cargo/bin:/opt/py-tools/bin:$PATH"

RUN apt-get update \
  && apt-get install -y --no-install-recommends \
    bash \
    bubblewrap \
    ca-certificates \
    curl \
    fd-find \
    git \
    jq \
    less \
    openssh-client \
    procps \
    python3 \
    python3-pip \
    python3-venv \
    ripgrep \
    sqlite3 \
    tini \
    tree \
    unzip \
  && ln -sf /usr/bin/fdfind /usr/local/bin/fd \
  && npm install -g pnpm@11.28.5 typescript typescript-language-server pyright \
  && npm cache clean --force \
  && python3 -m venv /opt/py-tools \
  && /opt/py-tools/bin/pip install --no-cache-dir ruff \
  && ln -sf /opt/py-tools/bin/ruff /usr/local/bin/ruff \
  && rm -rf /var/lib/apt/lists/*

# Optional Rust toolchain + rust-analyzer for 24x7 cloud Rust development & LSP navigation
RUN if [ "${INSTALL_RUST_TOOLCHAIN}" = "1" ]; then \
      apt-get update \
      && apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev \
      && rm -rf /var/lib/apt/lists/* \
      && TMP_DIR="$(mktemp -d)" \
      && curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o "${TMP_DIR}/rustup-init.sh" \
      && sh "${TMP_DIR}/rustup-init.sh" -y --profile minimal --default-toolchain stable --component clippy,rustfmt,rust-analyzer \
      && rm -rf "${TMP_DIR}" /usr/local/rustup/downloads /usr/local/rustup/tmp; \
    fi

# Optional headless Chromium + container-safe wrapper for Playwright MCP browser-use
RUN if [ "${INSTALL_PLAYWRIGHT_BROWSER}" = "1" ]; then \
      apt-get update \
      && apt-get install -y --no-install-recommends chromium fonts-liberation \
      && rm -rf /var/lib/apt/lists/* \
      && printf '#!/bin/sh\nexec /usr/bin/chromium --no-sandbox --disable-dev-shm-usage "$@"\n' > /usr/local/bin/chromium-headless \
      && chmod 0755 /usr/local/bin/chromium-headless; \
    fi

# Optional GitHub CLI (`gh`) and GitLab CLI (`glab` >= 1.122.0) for Forge PR/MR & self-managed GitLab
RUN if [ "${INSTALL_FORGE_CLIS}" = "1" ]; then \
      ARCH="$(dpkg --print-architecture)"; \
      TMP_DIR="$(mktemp -d)"; \
      curl -fsSL "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_${ARCH}.tar.gz" -o "${TMP_DIR}/gh.tar.gz" \
      && tar -xzf "${TMP_DIR}/gh.tar.gz" -C "${TMP_DIR}" \
      && install -m 0755 "${TMP_DIR}/gh_${GH_VERSION}_linux_${ARCH}/bin/gh" /usr/local/bin/gh \
      && curl -fsSL "https://gitlab.com/gitlab-org/cli/-/releases/v${GLAB_VERSION}/downloads/glab_${GLAB_VERSION}_linux_${ARCH}.tar.gz" -o "${TMP_DIR}/glab.tar.gz" \
      && tar -xzf "${TMP_DIR}/glab.tar.gz" -C "${TMP_DIR}" \
      && install -m 0755 "${TMP_DIR}/bin/glab" /usr/local/bin/glab \
      && rm -rf "${TMP_DIR}"; \
    fi

# Optional interactive Zsh + Starship prompt + autosuggestions/syntax-highlighting for session terminals
RUN if [ "${INSTALL_ZSH_STARSHIP}" = "1" ]; then \
      apt-get update \
      && apt-get install -y --no-install-recommends \
        zsh \
        zsh-autosuggestions \
        zsh-syntax-highlighting \
      && rm -rf /var/lib/apt/lists/* \
      && ARCH="$(dpkg --print-architecture)" \
      && case "${ARCH}" in \
           amd64) STARSHIP_ARCH="x86_64"; EZA_ASSET="eza_x86_64-unknown-linux-musl.tar.gz" ;; \
           arm64) STARSHIP_ARCH="aarch64"; EZA_ASSET="eza_aarch64-unknown-linux-gnu.tar.gz" ;; \
           *) echo "Unsupported architecture for starship/eza: ${ARCH}" >&2; exit 1 ;; \
         esac \
      && TMP_DIR="$(mktemp -d)" \
      && curl -fsSL "https://github.com/starship/starship/releases/download/v${STARSHIP_VERSION}/starship-${STARSHIP_ARCH}-unknown-linux-musl.tar.gz" -o "${TMP_DIR}/starship.tar.gz" \
      && tar -xzf "${TMP_DIR}/starship.tar.gz" -C "${TMP_DIR}" \
      && install -m 0755 "${TMP_DIR}/starship" /usr/local/bin/starship \
      && curl -fsSL "https://github.com/eza-community/eza/releases/download/v${EZA_VERSION}/${EZA_ASSET}" -o "${TMP_DIR}/eza.tar.gz" \
      && tar -xzf "${TMP_DIR}/eza.tar.gz" -C "${TMP_DIR}" \
      && install -m 0755 "${TMP_DIR}/eza" /usr/local/bin/eza \
      && rm -rf "${TMP_DIR}"; \
    fi

WORKDIR /app

COPY --from=builder /app /app
COPY dsh-stack/server /app/dsh-stack/server

RUN chmod +x \
    /app/dsh-stack/server/entrypoint.sh \
    /app/dsh-stack/server/profile/init-profile.mjs \
  && mkdir -p /var/lib/dsh /workspaces

# Runtime-only environment variables declared after build-time downloads so curl/npm/pip
# always use system CAs during image builds while runtime processes inherit custom CAs.
ENV NODE_ENV=production \
    DSH_HOME=/var/lib/dsh \
    DSH_PORT=3080 \
    DSH_PROFILE=api-server \
    DSH_WORKSPACE_ROOT=/workspaces \
    DSH_TELEMETRY_DISABLED=1 \
    DSH_ENABLE_LSP=1 \
    DSH_ENABLE_FORGE=0 \
    DSH_ENABLE_IM=0 \
    DSH_ENABLE_EXPERIMENTAL=0 \
    DSH_ENABLE_EXEC_HOST=0 \
    DSH_CHROMIUM_PATH=/usr/local/bin/chromium-headless \
    GH_CONFIG_DIR=/var/lib/dsh/gh \
    GLAB_CONFIG_DIR=/var/lib/dsh/glab \
    SSL_CERT_FILE=/var/lib/dsh/certs/combined-ca.crt \
    GIT_SSL_CAINFO=/var/lib/dsh/certs/combined-ca.crt \
    NODE_EXTRA_CA_CERTS=/var/lib/dsh/certs/combined-ca.crt \
    ZDOTDIR=/var/lib/dsh/shell \
    STARSHIP_CONFIG=/var/lib/dsh/shell/starship.toml \
    COLORTERM=truecolor

EXPOSE 3080

HEALTHCHECK --interval=15s --timeout=5s --start-period=30s --retries=4 \
  CMD sh -c 'HOST=$(hostname -i | awk "{print \$1}"); curl -fsS "http://${HOST}:${DSH_PORT:-3080}/healthz" >/dev/null'

ENTRYPOINT ["/usr/bin/tini", "--", "/app/dsh-stack/server/entrypoint.sh"]
