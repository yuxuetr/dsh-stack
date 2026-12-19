#!/usr/bin/env bash
set -euo pipefail

export DSH_HOME="${DSH_HOME:-/var/lib/dsh}"
PROFILE="${DSH_PROFILE:-api-server}"
WORKSPACE_ROOT="${DSH_WORKSPACE_ROOT:-/workspaces}"
BIND_PORT="${DSH_PORT:-3080}"

if [[ -z "${DSH_API_TOKEN:-}" ]]; then
  echo "[dsh-api-server] ERROR: DSH_API_TOKEN is required (minimum 32 bytes)." >&2
  exit 1
fi

if [[ "${#DSH_API_TOKEN}" -lt 32 ]]; then
  echo "[dsh-api-server] ERROR: DSH_API_TOKEN must be at least 32 characters." >&2
  exit 1
fi

# dsh-host-webserver rejects wildcard bind addresses (0.0.0.0 / ::).
# Resolve the container's concrete primary interface IP when DSH_HOST is unset.
if [[ -n "${DSH_HOST:-}" ]]; then
  BIND_HOST="${DSH_HOST}"
else
  BIND_HOST="$(hostname -i | awk '{print $1}')"
fi

if [[ -z "${BIND_HOST}" ]]; then
  echo "[dsh-api-server] ERROR: failed to resolve container bind IP address." >&2
  exit 1
fi

mkdir -p "${DSH_HOME}" "${WORKSPACE_ROOT}"

# Initialize persistent SSH & global Git configuration inside $DSH_HOME so container
# recreates preserve known_hosts, ssh/config, and git user/credential settings.
PERSISTENT_SSH_DIR="${DSH_HOME}/ssh"
mkdir -p "${PERSISTENT_SSH_DIR}"
chmod 700 "${PERSISTENT_SSH_DIR}"
touch "${PERSISTENT_SSH_DIR}/known_hosts"
chmod 600 "${PERSISTENT_SSH_DIR}/known_hosts"

if [[ -n "${HOME:-}" ]]; then
  if [[ -L "${HOME}/.ssh" ]]; then
    ln -sfn "${PERSISTENT_SSH_DIR}" "${HOME}/.ssh"
  elif [[ ! -e "${HOME}/.ssh" ]]; then
    ln -s "${PERSISTENT_SSH_DIR}" "${HOME}/.ssh"
  elif [[ -d "${HOME}/.ssh" ]] && [[ -z "$(ls -A "${HOME}/.ssh" 2>/dev/null || true)" ]]; then
    rmdir "${HOME}/.ssh" && ln -s "${PERSISTENT_SSH_DIR}" "${HOME}/.ssh"
  fi
fi

export GIT_CONFIG_GLOBAL="${GIT_CONFIG_GLOBAL:-${DSH_HOME}/gitconfig}"
if [[ ! -e "${GIT_CONFIG_GLOBAL}" ]]; then
  touch "${GIT_CONFIG_GLOBAL}"
  chmod 600 "${GIT_CONFIG_GLOBAL}"
fi

if [[ -z "${GIT_SSH_COMMAND:-}" ]]; then
  if [[ -f "${PERSISTENT_SSH_DIR}/config" ]]; then
    export GIT_SSH_COMMAND="ssh -F ${PERSISTENT_SSH_DIR}/config -o UserKnownHostsFile=${PERSISTENT_SSH_DIR}/known_hosts -o StrictHostKeyChecking=accept-new"
  else
    export GIT_SSH_COMMAND="ssh -o UserKnownHostsFile=${PERSISTENT_SSH_DIR}/known_hosts -o StrictHostKeyChecking=accept-new"
  fi
fi

# Persist GitHub (`gh`) and GitLab (`glab`) CLI credential stores inside $DSH_HOME
# so container rebuilds preserve sign-ins for GitHub, GHES, GitLab.com, and self-managed GitLab.
export GH_CONFIG_DIR="${GH_CONFIG_DIR:-${DSH_HOME}/gh}"
export GLAB_CONFIG_DIR="${GLAB_CONFIG_DIR:-${DSH_HOME}/glab}"
mkdir -p "${GH_CONFIG_DIR}" "${GLAB_CONFIG_DIR}"
chmod 700 "${GH_CONFIG_DIR}" "${GLAB_CONFIG_DIR}"

# Persist interactive Zsh + Starship shell configuration inside $DSH_HOME/shell.
# Seeds clean defaults once without ever overwriting user-synced dotfiles.
export ZDOTDIR="${ZDOTDIR:-${DSH_HOME}/shell}"
export STARSHIP_CONFIG="${STARSHIP_CONFIG:-${ZDOTDIR}/starship.toml}"
export COLORTERM="${COLORTERM:-truecolor}"
mkdir -p "${ZDOTDIR}"
chmod 700 "${ZDOTDIR}"

if [[ ! -f "${ZDOTDIR}/.zshrc" ]]; then
  cat > "${ZDOTDIR}/.zshrc" <<'ZSHRC'
# Managed bootstrap .zshrc for DSH remote interactive terminals.
# Place custom Linux-safe aliases or exports in $ZDOTDIR/.zshrc.local.
export TERM="${TERM:-xterm-256color}"
export COLORTERM="${COLORTERM:-truecolor}"

HISTFILE="${ZDOTDIR:-$HOME}/.zsh_history"
HISTSIZE=10000
SAVEHIST=10000
setopt APPEND_HISTORY SHARE_HISTORY HIST_IGNORE_DUPS HIST_IGNORE_SPACE AUTO_CD INTERACTIVE_COMMENTS

bindkey -e
bindkey '^[[H' beginning-of-line
bindkey '^[[F' end-of-line
bindkey '^[[3~' delete-char
bindkey '^[[1;5C' forward-word
bindkey '^[[1;5D' backward-word

autoload -Uz compinit
compinit -C -d "${ZDOTDIR:-$HOME}/.zcompdump" 2>/dev/null || true

if [[ -r /usr/share/zsh-autosuggestions/zsh-autosuggestions.zsh ]]; then
  source /usr/share/zsh-autosuggestions/zsh-autosuggestions.zsh
fi
if [[ -r /usr/share/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh ]]; then
  source /usr/share/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh
fi

if command -v eza >/dev/null 2>&1; then
  alias ls='eza --color=auto'
  alias ll='eza -lah --color=auto'
else
  if command -v dircolors >/dev/null 2>&1; then
    eval "$(dircolors -b)"
  fi
  alias ls='ls --color=auto'
  alias ll='ls -lah --color=auto'
fi
alias grep='grep --color=auto'

if [[ -r "${ZDOTDIR:-$HOME}/.zshrc.local" ]]; then
  source "${ZDOTDIR:-$HOME}/.zshrc.local"
fi

# Emit OSC 7 working-directory updates on each cd so remote terminal UIs track cwd live.
__dsh_emit_osc7() {
  printf '\033]7;file://%s%s\033\\' "${HOST:-localhost}" "$PWD"
}
autoload -Uz add-zsh-hook
add-zsh-hook chpwd __dsh_emit_osc7
__dsh_emit_osc7

if command -v starship >/dev/null 2>&1; then
  eval "$(starship init zsh)"
fi
ZSHRC
  chmod 600 "${ZDOTDIR}/.zshrc"
fi

if [[ ! -f "${STARSHIP_CONFIG}" ]]; then
  cat > "${STARSHIP_CONFIG}" <<'STARSHIP'
add_newline = false
command_timeout = 1000

[character]
success_symbol = "[❯](bold green)"
error_symbol = "[❯](bold red)"

[directory]
truncation_length = 4
truncate_to_repo = true

[git_branch]
symbol = " "
STARSHIP
  chmod 600 "${STARSHIP_CONFIG}"
fi

if [[ -n "${HOME:-}" ]]; then
  if [[ -L "${HOME}/.zshrc" || ! -e "${HOME}/.zshrc" ]]; then
    ln -sfn "${ZDOTDIR}/.zshrc" "${HOME}/.zshrc"
  fi
fi

if [[ -n "${DSH_DEFAULT_SHELL:-}" ]]; then
  export SHELL="${DSH_DEFAULT_SHELL}"
elif command -v zsh >/dev/null 2>&1; then
  export SHELL="$(command -v zsh)"
fi

# Materialize combined CA bundle (`$DSH_HOME/certs/combined-ca.crt`) from the system trust store
# plus any optional enterprise private HTTPS CA certificates (`$DSH_HOME/certs/*.crt|*.pem`),
# so both the server and interactive `docker exec` (`glab`, `gh`, `git`, Node) always have a valid bundle.
PERSISTENT_CERTS_DIR="${DSH_HOME}/certs"
mkdir -p "${PERSISTENT_CERTS_DIR}"
COMBINED_CA_BUNDLE="${PERSISTENT_CERTS_DIR}/combined-ca.crt"
SYS_CA_BUNDLE="/etc/ssl/certs/ca-certificates.crt"
shopt -s nullglob
RAW_CUSTOM_CERTS=("${PERSISTENT_CERTS_DIR}"/*.crt "${PERSISTENT_CERTS_DIR}"/*.pem)
shopt -u nullglob
CUSTOM_CERTS=()
if [[ "${#RAW_CUSTOM_CERTS[@]}" -gt 0 ]]; then
  for cert_file in "${RAW_CUSTOM_CERTS[@]}"; do
    if [[ "${cert_file}" != "${COMBINED_CA_BUNDLE}" && -f "${cert_file}" ]]; then
      CUSTOM_CERTS+=("${cert_file}")
    fi
  done
fi
if [[ -f "${SYS_CA_BUNDLE}" || "${#CUSTOM_CERTS[@]}" -gt 0 ]]; then
  TMP_CA_BUNDLE="${COMBINED_CA_BUNDLE}.tmp.$$"
  {
    if [[ -f "${SYS_CA_BUNDLE}" ]]; then
      cat "${SYS_CA_BUNDLE}"
    fi
    if [[ "${#CUSTOM_CERTS[@]}" -gt 0 ]]; then
      for cert_file in "${CUSTOM_CERTS[@]}"; do
        printf '\n'
        cat "${cert_file}"
      done
    fi
  } > "${TMP_CA_BUNDLE}"
  chmod 644 "${TMP_CA_BUNDLE}"
  mv -f "${TMP_CA_BUNDLE}" "${COMBINED_CA_BUNDLE}"
  export SSL_CERT_FILE="${SSL_CERT_FILE:-${COMBINED_CA_BUNDLE}}"
  export GIT_SSL_CAINFO="${GIT_SSL_CAINFO:-${COMBINED_CA_BUNDLE}}"
  export NODE_EXTRA_CA_CERTS="${NODE_EXTRA_CA_CERTS:-${COMBINED_CA_BUNDLE}}"
  if [[ "${#CUSTOM_CERTS[@]}" -gt 0 ]]; then
    echo "[dsh-api-server] Loaded ${#CUSTOM_CERTS[@]} custom CA certificate(s) into ${COMBINED_CA_BUNDLE}"
  fi
fi

# Idempotently initialize $DSH_HOME/profiles/<profile> without touching installed plugins.
node /app/dsh-stack/server/profile/init-profile.mjs "${PROFILE}"

# Build repeatable --trusted-host flags from comma/whitespace-separated DSH_TRUSTED_HOSTS.
TRUSTED_ARGS=()
if [[ -n "${DSH_TRUSTED_HOSTS:-}" ]]; then
  IFS=', ' read -r -a RAW_TRUSTED <<< "${DSH_TRUSTED_HOSTS}"
  for entry in "${RAW_TRUSTED[@]}"; do
    if [[ -n "${entry}" ]]; then
      TRUSTED_ARGS+=(--trusted-host "${entry}")
    fi
  done
fi

# Optional opt-in patch overlays:
# 1. LSP (`DSH_ENABLE_LSP=1`, mounted only when all configured language servers are present on PATH)
# 2. Browser Use (`DSH_ENABLE_BROWSER=1`, mounted only when Chromium executable is present)
# 3. Explicit comma-separated `DSH_EXTRA_PATCHES` (e.g. im-connector.patch.yml)
EXTRA_PATCH_ARGS=()
if [[ "${DSH_ENABLE_LSP:-0}" == "1" ]]; then
  if command -v rust-analyzer >/dev/null 2>&1 \
    && command -v typescript-language-server >/dev/null 2>&1 \
    && command -v pyright-langserver >/dev/null 2>&1; then
    EXTRA_PATCH_ARGS+=(--patch /app/dsh-stack/server/profile/lsp.patch.yml)
    echo "[dsh-api-server] LSP overlay enabled (rust-analyzer, typescript-language-server, pyright-langserver)"
  else
    echo "[dsh-api-server] WARN: DSH_ENABLE_LSP=1 but one or more language servers are missing on PATH; skipping lsp.patch.yml" >&2
  fi
fi

if [[ "${DSH_ENABLE_BROWSER:-0}" == "1" ]]; then
  CHROMIUM_BIN="${DSH_CHROMIUM_PATH:-/usr/local/bin/chromium-headless}"
  if [[ -x "${CHROMIUM_BIN}" ]]; then
    EXTRA_PATCH_ARGS+=(--patch /app/dsh-stack/server/profile/browser-use.patch.yml)
    echo "[dsh-api-server] Browser-use Playwright MCP overlay enabled (${CHROMIUM_BIN})"
  else
    echo "[dsh-api-server] WARN: DSH_ENABLE_BROWSER=1 but ${CHROMIUM_BIN} is not executable; skipping browser-use.patch.yml" >&2
  fi
fi

if [[ "${DSH_ENABLE_FORGE:-0}" == "1" ]]; then
  EXTRA_PATCH_ARGS+=(--patch /app/dsh-stack/server/profile/forge.patch.yml)
  echo "[dsh-api-server] Forge overlay enabled (GitHub / GHES / GitLab / self-managed GitLab)"
fi

if [[ "${DSH_ENABLE_IM:-0}" == "1" ]]; then
  EXTRA_PATCH_ARGS+=(--patch /app/dsh-stack/server/profile/im-connector.patch.yml)
  echo "[dsh-api-server] IM Connector overlay enabled (imConnector/* pure-Host Remote)"
fi

if [[ "${DSH_ENABLE_EXPERIMENTAL:-0}" == "1" ]]; then
  EXTRA_PATCH_ARGS+=(--patch /app/dsh-stack/server/profile/experimental.patch.yml)
  echo "[dsh-api-server] Experimental Host overlay enabled (auto-resume, session-search, hooks, ralph, auto-review, cot-translation, timeline)"
fi

if [[ "${DSH_ENABLE_EXEC_HOST:-0}" == "1" ]]; then
  EXTRA_PATCH_ARGS+=(--patch /app/dsh-stack/server/profile/exec-host.patch.yml)
  echo "[dsh-api-server] SSH Execution Host overlay enabled (execHostOption/* pure-Host Remote)"
fi

if [[ -n "${DSH_EXTRA_PATCHES:-}" ]]; then
  IFS=',' read -r -a RAW_PATCHES <<< "${DSH_EXTRA_PATCHES}"
  for p in "${RAW_PATCHES[@]}"; do
    p_trimmed="$(echo "${p}" | xargs)"
    if [[ -n "${p_trimmed}" ]]; then
      DUP=0
      for existing in "${EXTRA_PATCH_ARGS[@]}"; do
        if [[ "${existing}" == "${p_trimmed}" ]]; then
          DUP=1
          break
        fi
      done
      if [[ "${DUP}" -eq 0 ]]; then
        EXTRA_PATCH_ARGS+=(--patch "${p_trimmed}")
      fi
    fi
  done
fi

# Anchor process.cwd() at the mounted workspace root for default sandbox & session paths.
cd "${WORKSPACE_ROOT}"

echo "[dsh-api-server] starting profile=${PROFILE} bind=${BIND_HOST}:${BIND_PORT} home=${DSH_HOME} cwd=${WORKSPACE_ROOT}"

exec node \
  --heapsnapshot-near-heap-limit=1 \
  --report-on-fatalerror \
  /app/apps/cli/lib/bin.js \
  --profile "${PROFILE}" \
  --patch /app/packages/bundle/web-app/presets/standard.patch.yml \
  --patch /app/packages/bundle/web-app/presets/chat.patch.yml \
  --patch /app/packages/bundle/web-app/presets/ptc.patch.yml \
  --patch /app/packages/bundle/web-app/presets/minimal.patch.yml \
  --patch /app/packages/bundle/web-app/presets/cordis.patch.yml \
  "${EXTRA_PATCH_ARGS[@]}" \
  --host "${BIND_HOST}" \
  --port "${BIND_PORT}" \
  --no-open \
  "${TRUSTED_ARGS[@]}" \
  "$@"
