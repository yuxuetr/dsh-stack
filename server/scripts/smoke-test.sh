#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
LIVE_FLAG="${1:---live}"

echo "[smoke-test.sh] syncing local smoke-test.mjs into dsh-server container..."
ssh "${REMOTE_HOST}" "docker exec -i dsh-server sh -c 'cat > /tmp/dsh-smoke-test.mjs'" < "${SCRIPT_DIR}/smoke-test.mjs"

echo "[smoke-test.sh] preparing fixture workspace & skill on ${REMOTE_HOST}..."
ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" <<'REMOTE_PREP'
set -euo pipefail
REMOTE_DIR="$1"
SMOKE_WS="${REMOTE_DIR}/workspaces/smoke-demo"
mkdir -p "${SMOKE_WS}/.dsh/skills/smoke-check"
cat > "${SMOKE_WS}/smoke-target.txt" <<'EOF'
DSH_SMOKE_PAYLOAD_42
EOF
cat > "${SMOKE_WS}/.dsh/skills/smoke-check/SKILL.md" <<'EOF'
---
name: smoke-check
description: Smoke test fixture skill verifying workspace skill discovery.
---
# Smoke Check Skill
Used only by automated deployment verification.
EOF
REMOTE_PREP

echo "[smoke-test.sh] running protocol + live checks inside dsh-server container..."
OUTPUT="$(ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${LIVE_FLAG}" <<'REMOTE_RUN'
set -euo pipefail
REMOTE_DIR="$1"
LIVE_FLAG="$2"
docker exec dsh-server sh -c '
  HOST=$(hostname -i | awk "{print \$1}")
  DSH_URL="http://${HOST}:${DSH_PORT:-3080}" node /tmp/dsh-smoke-test.mjs '"${LIVE_FLAG}"'
'
REMOTE_RUN
)"
echo "${OUTPUT}"

SESSION_ID="$(printf '%s\n' "${OUTPUT}" | awk -F= '/^SMOKE_SESSION_ID=/{print $2}' | tail -n 1)"
MARKER="$(printf '%s\n' "${OUTPUT}" | awk -F= '/^SMOKE_MARKER=/{print $2}' | tail -n 1)"

if [[ -n "${SESSION_ID}" ]]; then
  echo "[smoke-test.sh] restarting dsh-server to verify persistence of session ${SESSION_ID}..."
  ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${SESSION_ID}" "${MARKER}" <<'REMOTE_RESTART'
set -euo pipefail
REMOTE_DIR="$1"
SESSION_ID="$2"
MARKER="$3"
cd "${REMOTE_DIR}"
docker compose restart dsh-server

for i in $(seq 1 40); do
  STATUS="$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' dsh-server 2>/dev/null || echo 'missing')"
  if [[ "${STATUS}" == "healthy" ]]; then
    break
  fi
  sleep 2
done

if [[ "${STATUS:-}" != "healthy" ]]; then
  echo "[smoke-test.sh] ERROR: dsh-server did not return healthy after restart (status=${STATUS:-unknown})" >&2
  docker logs --tail 60 dsh-server >&2 || true
  exit 1
fi

docker exec -e "DSH_SMOKE_MARKER=${MARKER}" dsh-server sh -c '
  HOST=$(hostname -i | awk "{print \$1}")
  DSH_URL="http://${HOST}:${DSH_PORT:-3080}" node /tmp/dsh-smoke-test.mjs --verify-session "'"${SESSION_ID}"'"
'
REMOTE_RESTART
fi

echo "[smoke-test.sh] verifying host loopback 127.0.0.1:23080/healthz on ${REMOTE_HOST}..."
ssh "${REMOTE_HOST}" 'curl -fsS http://127.0.0.1:23080/healthz && echo ""'
echo "[smoke-test.sh] COMPLETE"
