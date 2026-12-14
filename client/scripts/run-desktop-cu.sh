#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CLIENT_DIR="$(dirname "$SCRIPT_DIR")"
REMOTE_HOST="${DSH_SSH_HOST:-${DSH_REMOTE_HOST:-dsh-server}}"
LOCAL_PORT="${DSH_LOCAL_PORT:-23080}"
USE_TUNNEL=0
SOCK="/tmp/dsh-desktop-tunnel.sock"

for arg in "$@"; do
  case "$arg" in
    --tunnel) USE_TUNNEL=1 ;;
    *)
      echo "Usage: $0 [--tunnel]" >&2
      exit 2
      ;;
  esac
done

cleanup() {
  if [[ "$USE_TUNNEL" -eq 1 && -S "$SOCK" ]]; then
    ssh -S "$SOCK" -O exit "$REMOTE_HOST" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

echo "[dsh-app] compiling Tailwind CSS..."
node "$SCRIPT_DIR/build-css.mjs"

if [[ -z "${DSH_DEFAULT_API_TOKEN:-}" ]]; then
  TOKEN="$(ssh "$REMOTE_HOST" "awk -F= '/^DSH_API_TOKEN=/{print substr(\$0, index(\$0, \"=\") + 1)}' /data/dsh-server/.env")"
  if [[ -z "$TOKEN" ]]; then
    echo "[dsh-app] ERROR: DSH_API_TOKEN not found in ${REMOTE_HOST}:/data/dsh-server/.env" >&2
    exit 1
  fi
  export DSH_DEFAULT_API_TOKEN="$TOKEN"
fi

if [[ "$USE_TUNNEL" -eq 1 ]]; then
  echo "[dsh-app] opening SSH tunnel 127.0.0.1:${LOCAL_PORT} -> ${REMOTE_HOST}:127.0.0.1:23080..."
  rm -f "$SOCK"
  ssh -f -N -M -S "$SOCK" \
    -o ExitOnForwardFailure=yes \
    -o ServerAliveInterval=15 \
    -L "127.0.0.1:${LOCAL_PORT}:127.0.0.1:23080" \
    "$REMOTE_HOST" </dev/null >/dev/null 2>&1

  export DSH_DEFAULT_BASE_URL="http://127.0.0.1:${LOCAL_PORT}"
  export DSH_DEFAULT_HOST_NAME="远端云主机 (SSH 隧道)"
else
  export DSH_DEFAULT_BASE_URL="${DSH_DEFAULT_BASE_URL:-https://dsh.example.com}"
  export DSH_DEFAULT_HOST_NAME="${DSH_DEFAULT_HOST_NAME:-远端云主机 (HTTPS 公网)}"
fi

echo "[dsh-app] launching Dioxus Desktop client against ${DSH_DEFAULT_BASE_URL}..."
cargo run --manifest-path "$CLIENT_DIR/Cargo.toml" -p dsh-app --offline
