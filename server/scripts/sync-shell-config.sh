#!/usr/bin/env bash
set -euo pipefail

# Sync local Starship prompt configuration (and optional Linux-safe .zshrc.local)
# into the remote DSH server's persistent `$DSH_HOME/shell` directory without
# committing personal dotfiles into Git or restarting the running container.

REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
STARSHIP_SRC="${STARSHIP_CONFIG:-${HOME}/.config/starship.toml}"
ZSHRC_LOCAL_SRC=""
DRY_RUN=0

usage() {
  cat <<'EOF'
Usage: DSH_REMOTE_HOST=<ssh-host> sync-shell-config.sh [options]

Options:
  --starship <path>       Path to local starship.toml (default: $STARSHIP_CONFIG or ~/.config/starship.toml)
  --zshrc-local <path>    Optional Linux-safe shell snippet synced to remote data/shell/.zshrc.local
  --remote-host <host>    SSH host alias (overrides DSH_REMOTE_HOST)
  --remote-dir <dir>      Remote DSH data root (default: /data/dsh-server)
  --dry-run               Validate local inputs and print target remote paths without transferring
  -h, --help              Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --starship)
      [[ $# -ge 2 ]] || { echo "[sync-shell] ERROR: --starship requires a path" >&2; exit 2; }
      STARSHIP_SRC="$2"
      shift 2
      ;;
    --zshrc-local)
      [[ $# -ge 2 ]] || { echo "[sync-shell] ERROR: --zshrc-local requires a path" >&2; exit 2; }
      ZSHRC_LOCAL_SRC="$2"
      shift 2
      ;;
    --remote-host)
      [[ $# -ge 2 ]] || { echo "[sync-shell] ERROR: --remote-host requires a value" >&2; exit 2; }
      REMOTE_HOST="$2"
      shift 2
      ;;
    --remote-dir)
      [[ $# -ge 2 ]] || { echo "[sync-shell] ERROR: --remote-dir requires a value" >&2; exit 2; }
      REMOTE_DIR="$2"
      shift 2
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "[sync-shell] ERROR: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

SYNC_STARSHIP=0
if [[ -n "${STARSHIP_SRC}" ]]; then
  if [[ -f "${STARSHIP_SRC}" ]]; then
    SYNC_STARSHIP=1
  elif [[ -z "${ZSHRC_LOCAL_SRC}" ]]; then
    echo "[sync-shell] ERROR: starship config not found: ${STARSHIP_SRC}" >&2
    exit 1
  else
    echo "[sync-shell] NOTE: starship config not found at ${STARSHIP_SRC}; syncing --zshrc-local only"
  fi
fi

SYNC_ZSHRC_LOCAL=0
if [[ -n "${ZSHRC_LOCAL_SRC}" ]]; then
  if [[ ! -f "${ZSHRC_LOCAL_SRC}" ]]; then
    echo "[sync-shell] ERROR: zshrc-local file not found: ${ZSHRC_LOCAL_SRC}" >&2
    exit 1
  fi
  SYNC_ZSHRC_LOCAL=1
fi

REMOTE_SHELL_DIR="${REMOTE_DIR%/}/data/shell"

if [[ "${DRY_RUN}" -eq 1 ]]; then
  echo "[sync-shell] dry-run target=${REMOTE_HOST}:${REMOTE_SHELL_DIR}"
  if [[ "${SYNC_STARSHIP}" -eq 1 ]]; then
    echo "[sync-shell]   starship.toml <- ${STARSHIP_SRC}"
  fi
  if [[ "${SYNC_ZSHRC_LOCAL}" -eq 1 ]]; then
    echo "[sync-shell]   .zshrc.local  <- ${ZSHRC_LOCAL_SRC}"
  fi
  exit 0
fi

ssh "${REMOTE_HOST}" "mkdir -p '${REMOTE_SHELL_DIR}' && chmod 700 '${REMOTE_SHELL_DIR}'"

if [[ "${SYNC_STARSHIP}" -eq 1 ]]; then
  echo "[sync-shell] uploading ${STARSHIP_SRC} -> ${REMOTE_HOST}:${REMOTE_SHELL_DIR}/starship.toml"
  scp -q "${STARSHIP_SRC}" "${REMOTE_HOST}:${REMOTE_SHELL_DIR}/starship.toml"
  ssh "${REMOTE_HOST}" "chmod 600 '${REMOTE_SHELL_DIR}/starship.toml'"
fi

if [[ "${SYNC_ZSHRC_LOCAL}" -eq 1 ]]; then
  echo "[sync-shell] uploading ${ZSHRC_LOCAL_SRC} -> ${REMOTE_HOST}:${REMOTE_SHELL_DIR}/.zshrc.local"
  scp -q "${ZSHRC_LOCAL_SRC}" "${REMOTE_HOST}:${REMOTE_SHELL_DIR}/.zshrc.local"
  ssh "${REMOTE_HOST}" "chmod 600 '${REMOTE_SHELL_DIR}/.zshrc.local'"
fi

echo "[sync-shell] done! New remote zsh sessions will load the updated Starship/Zsh config immediately."
