#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
SOCK="/tmp/dsh-rs-tunnel.sock"
LOCAL_PORT="${DSH_LOCAL_PORT:-23080}"
USE_TUNNEL=0
EXTRA_TESTS=()
FILTER=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --tunnel) USE_TUNNEL=1; shift ;;
    --live-agent) EXTRA_TESTS+=(--test live_agent_turn); shift ;;
    --filter)
      if [[ $# -lt 2 ]]; then
        echo "Usage: $0 [--tunnel] [--live-agent] [--filter <test_name>]" >&2
        exit 2
      fi
      FILTER="$2"
      shift 2
      ;;
    *)
      echo "Usage: $0 [--tunnel] [--live-agent] [--filter <test_name>]" >&2
      exit 2
      ;;
  esac
done

cleanup() {
  if [[ "$USE_TUNNEL" -eq 1 && -S "$SOCK" ]]; then
    ssh -S "$SOCK" -O exit "${REMOTE_HOST}" >/dev/null 2>&1 || true
    rm -f "$SOCK"
  fi
}
trap cleanup EXIT

TOKEN="${DSH_TEST_TOKEN:-$(ssh "${REMOTE_HOST}" "awk -F= '/^DSH_API_TOKEN=/{print substr(\$0, index(\$0, \"=\") + 1)}' /data/dsh-server/.env")}"
if [[ -z "$TOKEN" ]]; then
  echo "ERROR: DSH_API_TOKEN missing in ${REMOTE_HOST}:/data/dsh-server/.env" >&2
  exit 1
fi

if [[ "$USE_TUNNEL" -eq 1 ]]; then
  rm -f "$SOCK"
  ssh -f -N -M -S "$SOCK" -o ExitOnForwardFailure=yes -L "${LOCAL_PORT}:127.0.0.1:23080" "${REMOTE_HOST}" </dev/null >/dev/null 2>&1
  TARGET_URL="http://127.0.0.1:${LOCAL_PORT}"
else
  TARGET_URL="${DSH_TEST_URL:-https://dsh.example.com}"
fi

echo "[test-live-cu] target=${TARGET_URL}"
CARGO_ARGS=(--manifest-path "${ROOT_DIR}/Cargo.toml" --offline)
if [[ -n "$FILTER" ]]; then
  CARGO_ARGS+=(--test live_features)
  TEST_ARGS=("$FILTER" --ignored --nocapture)
else
  CARGO_ARGS+=(--test live_cu --test live_hosts --test live_extensions --test live_runtime_settings --test live_features "${EXTRA_TESTS[@]}")
  TEST_ARGS=(--ignored --nocapture --test-threads=1)
fi
env -u http_proxy -u https_proxy -u HTTP_PROXY -u HTTPS_PROXY -u all_proxy -u ALL_PROXY \
  DSH_TEST_URL="$TARGET_URL" \
  DSH_TEST_TOKEN="$TOKEN" \
  cargo test "${CARGO_ARGS[@]}" -- "${TEST_ARGS[@]}"

if [[ -z "$FILTER" && "$USE_TUNNEL" -eq 0 ]]; then
  AUTH_PWA_SCRIPT="${ROOT_DIR}/../server/scripts/test-live-auth-pwa.sh"
  if [[ -x "$AUTH_PWA_SCRIPT" ]]; then
    echo "[test-live-cu] running live PWA + multi-device token revocation & audit checks..."
    DSH_TEST_URL="$TARGET_URL" DSH_TEST_TOKEN="$TOKEN" bash "$AUTH_PWA_SCRIPT"
  fi
fi
