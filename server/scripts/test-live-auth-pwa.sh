#!/usr/bin/env bash
set -euo pipefail

# Live verification against a running DSH Server (set DSH_TEST_URL / DSH_REMOTE_HOST):
# 1. PWA manifest, service worker headers, and icon endpoints
# 2. Multi-device token creation, concurrent Bearer + Web Cookie auth, immediate
#    single-device revocation (invalidating both Bearer and Cookie without
#    disrupting other devices or primary token), and audit log zero-leak check.
#
# Never prints plaintext tokens or cookie values to stdout/stderr.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MANAGE_TOKENS="${SCRIPT_DIR}/manage-tokens.sh"
TARGET_URL="${DSH_TEST_URL:-https://dsh.example.com}"
TARGET_URL="${TARGET_URL%/}"
REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
AUDIT_FILE="${DSH_AUTH_AUDIT_LOG:-${REMOTE_DIR}/data/auth-audit.jsonl}"

# Detect curl proxy cleanly (never proxy loopback; honor macOS scutil proxy for public HTTPS)
CURL_PROXY_ARGS=()
if [[ "${TARGET_URL}" =~ ^https?://(127\.0\.0\.1|localhost)(:|/|$) ]]; then
  CURL_PROXY_ARGS=(--noproxy '*')
elif [[ -n "${DSH_CURL_PROXY:-}" ]]; then
  CURL_PROXY_ARGS=(--proxy "${DSH_CURL_PROXY}")
elif command -v scutil >/dev/null 2>&1; then
  SC_PROXY="$(scutil --proxy 2>/dev/null || true)"
  HTTP_EN="$(awk '/HTTPEnable[[:space:]]*:/ {print $3}' <<< "${SC_PROXY}" | head -n1)"
  HTTP_HOST="$(awk '/HTTPProxy[[:space:]]*:/ {print $3}' <<< "${SC_PROXY}" | head -n1)"
  HTTP_PORT="$(awk '/HTTPPort[[:space:]]*:/ {print $3}' <<< "${SC_PROXY}" | head -n1)"
  if [[ "${HTTP_EN}" == "1" && -n "${HTTP_HOST}" && -n "${HTTP_PORT}" ]]; then
    CURL_PROXY_ARGS=(--proxy "http://${HTTP_HOST}:${HTTP_PORT}")
  fi
fi

WORK_DIR="$(mktemp -d)"
chmod 700 "${WORK_DIR}"
ID_A="smoke-a-$(date -u +%Y%m%d%H%M%S)"
ID_B="smoke-b-$(date -u +%Y%m%d%H%M%S)"
CREATED_A=0
CREATED_B=0

cleanup() {
  if [[ "${CREATED_A}" == "1" ]]; then
    "${MANAGE_TOKENS}" delete "${ID_A}" >/dev/null 2>&1 || true
  fi
  if [[ "${CREATED_B}" == "1" ]]; then
    "${MANAGE_TOKENS}" delete "${ID_B}" >/dev/null 2>&1 || true
  fi
  rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

curl_req() {
  local attempt=1
  local rc=0
  while [[ "${attempt}" -le 3 ]]; do
    if env -u http_proxy -u https_proxy -u HTTP_PROXY -u HTTPS_PROXY -u all_proxy -u ALL_PROXY \
      curl -sS --connect-timeout 15 --max-time 30 "${CURL_PROXY_ARGS[@]}" "$@"; then
      return 0
    else
      rc=$?
    fi
    attempt=$((attempt + 1))
    sleep 1
  done
  return "${rc}"
}

echo "[live-auth-pwa] 1/3 verifying PWA manifest, service worker headers, and icons on ${TARGET_URL}..."
MANIFEST_HEADERS="${WORK_DIR}/manifest.hdr"
MANIFEST_BODY="${WORK_DIR}/manifest.json"
MANIFEST_CODE="$(curl_req -D "${MANIFEST_HEADERS}" -o "${MANIFEST_BODY}" -w '%{http_code}' "${TARGET_URL}/manifest.webmanifest")"
[[ "${MANIFEST_CODE}" == "200" ]] || { echo "FAIL: /manifest.webmanifest returned HTTP ${MANIFEST_CODE}" >&2; exit 1; }
grep -iq '^content-type:.*application/manifest+json' "${MANIFEST_HEADERS}" || { echo "FAIL: wrong manifest Content-Type" >&2; exit 1; }
grep -q '"display": "standalone"' "${MANIFEST_BODY}" || { echo "FAIL: manifest missing standalone display" >&2; exit 1; }

SW_HEADERS="${WORK_DIR}/sw.hdr"
SW_CODE="$(curl_req -D "${SW_HEADERS}" -o "${WORK_DIR}/sw.js" -w '%{http_code}' "${TARGET_URL}/sw.js")"
[[ "${SW_CODE}" == "200" ]] || { echo "FAIL: /sw.js returned HTTP ${SW_CODE}" >&2; exit 1; }
grep -iq '^cache-control:.*no-cache' "${SW_HEADERS}" || { echo "FAIL: /sw.js missing no-cache" >&2; exit 1; }
grep -iq '^service-worker-allowed:[[:space:]]*/' "${SW_HEADERS}" || { echo "FAIL: /sw.js missing Service-Worker-Allowed: /" >&2; exit 1; }

for icon in /icons/icon-192.png /icons/icon-512.png; do
  ICON_CODE="$(curl_req -o /dev/null -w '%{http_code}' "${TARGET_URL}${icon}")"
  [[ "${ICON_CODE}" == "200" ]] || { echo "FAIL: ${icon} returned HTTP ${ICON_CODE}" >&2; exit 1; }
done
echo "[live-auth-pwa] PWA checks PASSED"

echo "[live-auth-pwa] 2/3 testing multi-device Bearer + Cookie auth and single-device revocation..."
PRIMARY_TOKEN="${DSH_TEST_TOKEN:-$(ssh "${REMOTE_HOST}" "awk -F= '/^DSH_API_TOKEN=/{print substr(\$0, index(\$0, \"=\") + 1)}' '${REMOTE_DIR}/.env'")}"
[[ -n "${PRIMARY_TOKEN}" ]] || { echo "FAIL: missing primary DSH_API_TOKEN" >&2; exit 1; }

LINE_A="$("${MANAGE_TOKENS}" add "Live Smoke Device A" --id "${ID_A}" --raw)"
CREATED_A=1
TOKEN_A="${LINE_A#*$'\t'}"

LINE_B="$("${MANAGE_TOKENS}" add "Live Smoke Device B" --id "${ID_B}" --raw)"
CREATED_B=1
TOKEN_B="${LINE_B#*$'\t'}"

JAR_A="${WORK_DIR}/jar-a.txt"
JAR_B="${WORK_DIR}/jar-b.txt"
touch "${JAR_A}" "${JAR_B}"
chmod 600 "${JAR_A}" "${JAR_B}"

# Exchange both device tokens for distinct HttpOnly session cookies
LOGIN_A_BODY="${WORK_DIR}/login-a.json"
LOGIN_A_CODE="$(curl_req -X POST -H "Authorization: Bearer ${TOKEN_A}" -c "${JAR_A}" -o "${LOGIN_A_BODY}" -w '%{http_code}' "${TARGET_URL}/auth/session")"
[[ "${LOGIN_A_CODE}" == "200" ]] || { echo "FAIL: Device A /auth/session returned ${LOGIN_A_CODE}" >&2; exit 1; }
grep -q "\"tokenId\":\"${ID_A}\"" "${LOGIN_A_BODY}" || { echo "FAIL: Device A login missing tokenId" >&2; exit 1; }

LOGIN_B_BODY="${WORK_DIR}/login-b.json"
LOGIN_B_CODE="$(curl_req -X POST -H "Authorization: Bearer ${TOKEN_B}" -c "${JAR_B}" -o "${LOGIN_B_BODY}" -w '%{http_code}' "${TARGET_URL}/auth/session")"
[[ "${LOGIN_B_CODE}" == "200" ]] || { echo "FAIL: Device B /auth/session returned ${LOGIN_B_CODE}" >&2; exit 1; }
grep -q "\"tokenId\":\"${ID_B}\"" "${LOGIN_B_BODY}" || { echo "FAIL: Device B login missing tokenId" >&2; exit 1; }

COOKIE_A_VAL="$(awk '$6 == "dsh_session" {print $7}' "${JAR_A}" | tail -n1)"
COOKIE_B_VAL="$(awk '$6 == "dsh_session" {print $7}' "${JAR_B}" | tail -n1)"
[[ -n "${COOKIE_A_VAL}" && -n "${COOKIE_B_VAL}" && "${COOKIE_A_VAL}" != "${COOKIE_B_VAL}" ]] || {
  echo "FAIL: expected two distinct device-bound cookies" >&2
  exit 1
}

RPC_BODY='{"_request":{"limit":1}}'
rpc_bearer_code() {
  local tok="$1"
  curl_req -X POST -H 'Content-Type: application/json' -H "Authorization: Bearer ${tok}" -d "${RPC_BODY}" -o /dev/null -w '%{http_code}' "${TARGET_URL}/api/session/list"
}
rpc_cookie_code() {
  local jar="$1"
  curl_req -X POST -H 'Content-Type: application/json' -b "${jar}" -d "${RPC_BODY}" -o /dev/null -w '%{http_code}' "${TARGET_URL}/api/session/list"
}

[[ "$(rpc_bearer_code "${TOKEN_A}")" == "200" ]] || { echo "FAIL: Device A Bearer RPC expected 200" >&2; exit 1; }
[[ "$(rpc_cookie_code "${JAR_A}")" == "200" ]] || { echo "FAIL: Device A Cookie RPC expected 200" >&2; exit 1; }
[[ "$(rpc_bearer_code "${TOKEN_B}")" == "200" ]] || { echo "FAIL: Device B Bearer RPC expected 200" >&2; exit 1; }
[[ "$(rpc_cookie_code "${JAR_B}")" == "200" ]] || { echo "FAIL: Device B Cookie RPC expected 200" >&2; exit 1; }
[[ "$(rpc_bearer_code "${PRIMARY_TOKEN}")" == "200" ]] || { echo "FAIL: Primary Bearer RPC expected 200" >&2; exit 1; }

# Revoke ONLY Device A — must invalidate BOTH Bearer and Cookie immediately without affecting Device B or Primary
"${MANAGE_TOKENS}" revoke "${ID_A}" >/dev/null

REV_BEARER_CODE="$(rpc_bearer_code "${TOKEN_A}")"
REV_COOKIE_CODE="$(rpc_cookie_code "${JAR_A}")"
[[ "${REV_BEARER_CODE}" == "401" ]] || { echo "FAIL: Revoked Device A Bearer expected 401, got ${REV_BEARER_CODE}" >&2; exit 1; }
[[ "${REV_COOKIE_CODE}" == "401" ]] || { echo "FAIL: Revoked Device A Cookie expected 401, got ${REV_COOKIE_CODE}" >&2; exit 1; }

STATUS_A_AFTER="$(curl_req -b "${JAR_A}" "${TARGET_URL}/auth/status")"
grep -q '"authenticated":false' <<< "${STATUS_A_AFTER}" || { echo "FAIL: Revoked Device A /auth/status expected authenticated:false" >&2; exit 1; }

# Device B and Primary MUST still succeed uninterrupted
[[ "$(rpc_bearer_code "${TOKEN_B}")" == "200" ]] || { echo "FAIL: Device B Bearer broke after Device A revocation" >&2; exit 1; }
[[ "$(rpc_cookie_code "${JAR_B}")" == "200" ]] || { echo "FAIL: Device B Cookie broke after Device A revocation" >&2; exit 1; }
[[ "$(rpc_bearer_code "${PRIMARY_TOKEN}")" == "200" ]] || { echo "FAIL: Primary Bearer broke after Device A revocation" >&2; exit 1; }
echo "[live-auth-pwa] multi-device auth & immediate single-device revocation PASSED"

echo "[live-auth-pwa] 3/3 verifying redacted auth audit log (zero plaintext token/cookie leaks)..."
AUDIT_LOCAL="${WORK_DIR}/audit-tail.jsonl"
ssh "${REMOTE_HOST}" "tail -n 100 '${AUDIT_FILE}'" > "${AUDIT_LOCAL}"
python3 - "${AUDIT_LOCAL}" "${ID_A}" "${ID_B}" "${PRIMARY_TOKEN}" "${TOKEN_A}" "${TOKEN_B}" "${COOKIE_A_VAL}" "${COOKIE_B_VAL}" <<'PY_AUDIT'
import json, sys

audit_path, id_a, id_b, primary_tok, tok_a, tok_b, cookie_a, cookie_b = sys.argv[1:9]
with open(audit_path, "r", encoding="utf-8") as fh:
  raw = fh.read()
for label, secret in [
  ("primary_token", primary_tok),
  ("token_a", tok_a),
  ("token_b", tok_b),
  ("cookie_a", cookie_a),
  ("cookie_b", cookie_b),
]:
  if secret and secret in raw:
    raise SystemExit(f"FAIL: audit log leaked {label}!")

records = [json.loads(line) for line in raw.splitlines() if line.strip()]
has_login_a = any(r.get("event") == "session_login_ok" and r.get("tokenId") == id_a for r in records)
has_login_b = any(r.get("event") == "session_login_ok" and r.get("tokenId") == id_b for r in records)
has_revoked_a = any(r.get("event") == "token_revoked_reject" and r.get("tokenId") == id_a for r in records)
has_ok_b = any(r.get("event") == "auth_ok" and r.get("tokenId") == id_b for r in records)

if not (has_login_a and has_login_b and has_revoked_a and has_ok_b):
  raise SystemExit(
    f"FAIL: missing expected audit events: login_a={has_login_a} login_b={has_login_b} revoked_a={has_revoked_a} ok_b={has_ok_b}"
  )

print(f"[live-auth-pwa] audit log verified ({len(records)} recent entries, 0 secret leaks)")
PY_AUDIT
echo "[live-auth-pwa] ALL LIVE CHECKS PASSED"
