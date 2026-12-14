#!/usr/bin/env bash
set -euo pipefail

# Safe operator helper for enabling/checking/disabling the pure-Host IM Connector
# overlay (Feishu / Lark & Telegram) on remote `/data/dsh-server/.env`.
#
# Security guarantees:
# - Never prints or logs Bot tokens or App secrets.
# - Refuses enabling without explicit non-empty `--allow-users` or `--allow-chats` allowlist.
# - Preserves `chmod 600` permissions on remote `/data/dsh-server/.env`.

REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
IM_PATCH_PATH="/app/dsh-stack/server/profile/im-connector.patch.yml"
ACTION=""
ALLOW_USERS=""
ALLOW_CHATS=""
DRY_RUN=0

usage() {
  cat <<'EOF'
Usage:
  configure-im.sh --check [--host <ssh-host>]
  configure-im.sh --enable-lark --allow-users <id1,id2> [--allow-chats <chat1>] [--dry-run]
  configure-im.sh --enable-telegram --allow-users <id1,id2> [--allow-chats <chat1>] [--dry-run]
  configure-im.sh --disable [--dry-run]

Notes:
  - For --enable-telegram, supply the bot token via stdin or env `DSH_TELEGRAM_BOT_TOKEN`
    (never passed as a CLI argument so it stays out of shell history and ps output).
  - For --enable-lark, after activating the overlay, store Feishu App ID & Secret via
    the encrypted Credentials tab in DSH Desktop (`credentials/set`) and create the bot
    with explicit `access.users` / `access.chats` allowlists.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) ACTION="check"; shift ;;
    --enable-lark) ACTION="enable-lark"; shift ;;
    --enable-telegram) ACTION="enable-telegram"; shift ;;
    --disable) ACTION="disable"; shift ;;
    --allow-users) ALLOW_USERS="${2:-}"; shift 2 ;;
    --allow-chats) ALLOW_CHATS="${2:-}"; shift 2 ;;
    --host) REMOTE_HOST="${2:-}"; shift 2 ;;
    --remote-dir) REMOTE_DIR="${2:-}"; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ -z "${ACTION}" ]]; then
  usage >&2
  exit 2
fi

if [[ "${ACTION}" == "enable-lark" || "${ACTION}" == "enable-telegram" ]]; then
  if [[ -z "${ALLOW_USERS// /}" && -z "${ALLOW_CHATS// /}" ]]; then
    echo "[configure-im] ERROR: explicit allowlist required (--allow-users and/or --allow-chats). Refusing open wildcard bot." >&2
    exit 2
  fi
  if [[ "${ALLOW_USERS}" == *"*"* || "${ALLOW_CHATS}" == *"*"* ]]; then
    echo "[configure-im] ERROR: wildcard '*' is forbidden in IM allowlists." >&2
    exit 2
  fi
fi

if [[ "${ACTION}" == "check" ]]; then
  ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${IM_PATCH_PATH}" <<'REMOTE_CHECK'
set -euo pipefail
ENV_FILE="$1/.env"
IM_PATCH="$2"
if [[ ! -f "${ENV_FILE}" ]]; then
  echo "[configure-im] .env not found at ${ENV_FILE}"
  exit 1
fi
EXTRA="$(awk -F= '/^DSH_EXTRA_PATCHES=/{print substr($0, index($0, "=")+1)}' "${ENV_FILE}" | tail -n 1)"
HAS_TG="$(awk -F= '/^DSH_TELEGRAM_BOT_TOKEN=/{if (length(substr($0, index($0, "=")+1)) > 0) print "yes"}' "${ENV_FILE}" | tail -n 1)"
HAS_LSP="$(awk -F= '/^DSH_ENABLE_LSP=/{print substr($0, index($0, "=")+1)}' "${ENV_FILE}" | tail -n 1)"
HAS_BROWSER="$(awk -F= '/^DSH_ENABLE_BROWSER=/{print substr($0, index($0, "=")+1)}' "${ENV_FILE}" | tail -n 1)"
echo "[configure-im] IM overlay active in .env : $([[ "${EXTRA}" == *"${IM_PATCH}"* ]] && echo yes || echo no)"
echo "[configure-im] Telegram token configured : ${HAS_TG:-no}"
echo "[configure-im] DSH_ENABLE_LSP            : ${HAS_LSP:-1 (default)}"
echo "[configure-im] DSH_ENABLE_BROWSER        : ${HAS_BROWSER:-0 (default)}"
REMOTE_CHECK
  exit 0
fi

if [[ "${DRY_RUN}" -eq 1 ]]; then
  echo "[configure-im] DRY-RUN action=${ACTION} host=${REMOTE_HOST} remote_dir=${REMOTE_DIR}"
  echo "[configure-im] allow_users=${ALLOW_USERS:-<none>} allow_chats=${ALLOW_CHATS:-<none>}"
  echo "[configure-im] target overlay=${IM_PATCH_PATH}"
  exit 0
fi

if [[ "${ACTION}" == "disable" ]]; then
  ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${IM_PATCH_PATH}" <<'REMOTE_DISABLE'
set -euo pipefail
REMOTE_DIR="$1"
IM_PATCH="$2"
ENV_FILE="${REMOTE_DIR}/.env"
umask 077
python3 - "${ENV_FILE}" "${IM_PATCH}" <<'PY'
import sys, pathlib
env_path = pathlib.Path(sys.argv[1])
im_patch = sys.argv[2]
lines = env_path.read_text().splitlines() if env_path.exists() else []
out = []
for line in lines:
    if line.startswith("DSH_EXTRA_PATCHES="):
        val = line.split("=", 1)[1]
        kept = [p.strip() for p in val.split(",") if p.strip() and p.strip() != im_patch]
        if kept:
            out.append("DSH_EXTRA_PATCHES=" + ",".join(kept))
    elif line.startswith("DSH_TELEGRAM_BOT_TOKEN=") or line.startswith("DSH_IM_ALLOW_"):
        continue
    else:
        out.append(line)
env_path.write_text("\n".join(out) + "\n")
PY
chmod 600 "${ENV_FILE}"
cd "${REMOTE_DIR}" && docker compose up -d --force-recreate --no-build dsh-server
REMOTE_DISABLE
  echo "[configure-im] IM overlay disabled and dsh-server recreated cleanly."
  exit 0
fi

TG_TOKEN=""
if [[ "${ACTION}" == "enable-telegram" ]]; then
  TG_TOKEN="${DSH_TELEGRAM_BOT_TOKEN:-}"
  if [[ -z "${TG_TOKEN}" ]]; then
    read -r -s -p "Enter Telegram Bot Token (input hidden): " TG_TOKEN
    echo ""
  fi
  if [[ -z "${TG_TOKEN}" ]]; then
    echo "[configure-im] ERROR: Telegram Bot Token cannot be empty." >&2
    exit 2
  fi
fi

# Pass secrets over stdin only (never in SSH argv) and preserve 0600 on remote .env.
printf '%s\n' "${TG_TOKEN}" | ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${IM_PATCH_PATH}" "${ACTION}" "${ALLOW_USERS}" "${ALLOW_CHATS}" <<'REMOTE_ENABLE'
set -euo pipefail
REMOTE_DIR="$1"
IM_PATCH="$2"
ACTION="$3"
ALLOW_USERS="$4"
ALLOW_CHATS="$5"
IFS= read -r TG_TOKEN || true
ENV_FILE="${REMOTE_DIR}/.env"
umask 077
python3 - "${ENV_FILE}" "${IM_PATCH}" "${ACTION}" "${ALLOW_USERS}" "${ALLOW_CHATS}" "${TG_TOKEN}" <<'PY'
import sys, pathlib
env_path, im_patch, action, users, chats, tg_token = sys.argv[1:7]
p = pathlib.Path(env_path)
lines = p.read_text().splitlines() if p.exists() else []
out = []
saw_extra = False
for line in lines:
    if line.startswith("DSH_EXTRA_PATCHES="):
        val = line.split("=", 1)[1]
        parts = [x.strip() for x in val.split(",") if x.strip()]
        if im_patch not in parts:
            parts.append(im_patch)
        out.append("DSH_EXTRA_PATCHES=" + ",".join(parts))
        saw_extra = True
    elif line.startswith("DSH_IM_ALLOW_USERS=") or line.startswith("DSH_IM_ALLOW_CHATS="):
        continue
    elif action == "enable-telegram" and line.startswith("DSH_TELEGRAM_BOT_TOKEN="):
        continue
    else:
        out.append(line)
if not saw_extra:
    out.append(f"DSH_EXTRA_PATCHES={im_patch}")
if users:
    out.append(f"DSH_IM_ALLOW_USERS={users}")
if chats:
    out.append(f"DSH_IM_ALLOW_CHATS={chats}")
if action == "enable-telegram" and tg_token:
    out.append(f"DSH_TELEGRAM_BOT_TOKEN={tg_token}")
p.write_text("\n".join(out) + "\n")
PY
chmod 600 "${ENV_FILE}"
cd "${REMOTE_DIR}" && docker compose up -d --force-recreate --no-build dsh-server
REMOTE_ENABLE

echo "[configure-im] IM overlay enabled (${ACTION}) with explicit allowlist; dsh-server recreated."
