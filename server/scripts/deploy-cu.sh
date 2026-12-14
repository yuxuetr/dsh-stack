#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
IMAGE_REPO="dsh-server"
RETAIN_TAGS=3
MODE="deploy"
NO_BUILD=0
ROLLBACK_TAG="previous"

usage() {
  cat <<'EOF'
Usage: deploy-cu.sh [options]

Options:
  --no-build             Sync source/profile and recreate dsh-server without rebuilding the Docker image
  --retain-tags <N>      Number of timestamped dsh-server:v* image tags to retain (default: 3)
  --rollback [tag]       Roll back dsh-server to dsh-server:<tag> (default: previous) without touching sibling containers
  --list-tags            Show available dsh-server image tags and currently running image on remote host
  -h, --help             Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-build)
      NO_BUILD=1
      shift
      ;;
    --retain-tags)
      [[ $# -ge 2 ]] || { echo "[deploy-cu] ERROR: --retain-tags requires a number" >&2; exit 2; }
      RETAIN_TAGS="$2"
      shift 2
      ;;
    --rollback)
      MODE="rollback"
      if [[ $# -ge 2 && "$2" != --* ]]; then
        ROLLBACK_TAG="$2"
        shift 2
      else
        shift
      fi
      ;;
    --list-tags)
      MODE="list-tags"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "[deploy-cu] ERROR: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if ! [[ "${RETAIN_TAGS}" =~ ^[0-9]+$ ]] || [[ "${RETAIN_TAGS}" -lt 1 ]]; then
  echo "[deploy-cu] ERROR: --retain-tags must be a positive integer" >&2
  exit 2
fi

if [[ "${MODE}" == "list-tags" ]]; then
  ssh "${REMOTE_HOST}" "bash -s" -- "${IMAGE_REPO}" <<'REMOTE_TAGS'
set -euo pipefail
IMAGE_REPO="$1"
echo "[deploy-cu] running container:"
docker inspect --format '  name={{.Name}} status={{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}} configImage={{.Config.Image}} imageId={{.Image}}' dsh-server 2>/dev/null || echo "  dsh-server is not running"
echo "[deploy-cu] tagged images:"
docker images "${IMAGE_REPO}" --format 'table {{.Repository}}:{{.Tag}}\t{{.ID}}\t{{.CreatedAt}}\t{{.Size}}'
REMOTE_TAGS
  exit 0
fi

if [[ "${MODE}" == "rollback" ]]; then
  echo "[deploy-cu] rolling back ${REMOTE_HOST} dsh-server to ${IMAGE_REPO}:${ROLLBACK_TAG}..."
  ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${IMAGE_REPO}" "${ROLLBACK_TAG}" <<'REMOTE_ROLLBACK'
set -euo pipefail
REMOTE_DIR="$1"
IMAGE_REPO="$2"
ROLLBACK_TAG="$3"

TARGET_REF="${IMAGE_REPO}:${ROLLBACK_TAG}"
if ! docker image inspect "${TARGET_REF}" >/dev/null 2>&1; then
  echo "[deploy-cu] ERROR: rollback image not found: ${TARGET_REF}" >&2
  docker images "${IMAGE_REPO}" --format '  {{.Repository}}:{{.Tag}} {{.ID}} {{.CreatedAt}}' >&2
  exit 1
fi

CURRENT_ID="$(docker inspect --format '{{.Image}}' dsh-server 2>/dev/null || true)"
TARGET_ID="$(docker image inspect --format '{{.Id}}' "${TARGET_REF}")"
if [[ -n "${CURRENT_ID}" && "${CURRENT_ID}" != "${TARGET_ID}" ]]; then
  docker tag "${CURRENT_ID}" "${IMAGE_REPO}:pre-rollback"
  echo "[deploy-cu] saved current running image as ${IMAGE_REPO}:pre-rollback (${CURRENT_ID:7:12})"
fi

docker tag "${TARGET_REF}" "${IMAGE_REPO}:latest"
cd "${REMOTE_DIR}"
docker compose up -d --no-build --force-recreate dsh-server

echo "[deploy-cu] waiting for dsh-server healthcheck after rollback..."
for i in $(seq 1 40); do
  STATUS="$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' dsh-server 2>/dev/null || echo 'missing')"
  if [[ "${STATUS}" == "healthy" ]]; then
    echo "[deploy-cu] rollback healthy! active=${TARGET_REF} (${TARGET_ID:7:12})"
    docker ps --filter name=dsh-server --format 'table {{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}'
    exit 0
  fi
  if [[ "${STATUS}" == "exited" || "${STATUS}" == "dead" ]]; then
    echo "[deploy-cu] ERROR: dsh-server entered state ${STATUS} during rollback" >&2
    docker logs --tail 80 dsh-server >&2 || true
    exit 1
  fi
  sleep 2
done

echo "[deploy-cu] ERROR: timed out waiting for healthy status after rollback (last=${STATUS:-unknown})" >&2
docker logs --tail 80 dsh-server >&2 || true
exit 1
REMOTE_ROLLBACK
  exit 0
fi

echo "[deploy-cu] repo=${REPO_ROOT} target=${REMOTE_HOST}:${REMOTE_DIR} no_build=${NO_BUILD} retain_tags=${RETAIN_TAGS}"

# 1. Ensure remote layout and safe .env (preserve existing keys such as DEEPSEEK_API_KEY)
ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" <<'REMOTE_PREP'
set -euo pipefail
REMOTE_DIR="$1"
mkdir -p "${REMOTE_DIR}/src" "${REMOTE_DIR}/data" "${REMOTE_DIR}/workspaces" "${REMOTE_DIR}/web-dist" "${REMOTE_DIR}/backups"
chmod 700 "${REMOTE_DIR}/backups"

ENV_FILE="${REMOTE_DIR}/.env"
touch "${ENV_FILE}"
chmod 600 "${ENV_FILE}"

if ! grep -q '^DEEPSEEK_API_KEY=' "${ENV_FILE}"; then
  echo "[deploy-cu] ERROR: DEEPSEEK_API_KEY not found in ${ENV_FILE}" >&2
  exit 1
fi

if ! grep -q '^DSH_API_TOKEN=' "${ENV_FILE}"; then
  TOKEN="$(openssl rand -hex 32)"
  printf '\nDSH_API_TOKEN=%s\n' "${TOKEN}" >> "${ENV_FILE}"
  echo "[deploy-cu] generated new DSH_API_TOKEN in ${ENV_FILE}"
fi

if ! grep -q '^DSH_TRUSTED_HOSTS=' "${ENV_FILE}"; then
  printf 'DSH_TRUSTED_HOSTS=127.0.0.1:23080,localhost:23080\n' >> "${ENV_FILE}"
  echo "[deploy-cu] added default DSH_TRUSTED_HOSTS to ${ENV_FILE}"
fi
REMOTE_PREP

# 2. Sync slim source tree to /data/dsh-server/src
echo "[deploy-cu] syncing source tree via rsync..."
rsync -az --delete \
  --exclude '.git' \
  --exclude '.github' \
  --exclude '.agents' \
  --exclude '.env' \
  --exclude '.env.*' \
  --exclude 'node_modules' \
  --exclude '**/node_modules' \
  --exclude '**/lib' \
  --exclude '**/dist' \
  --exclude '**/*.tsbuildinfo' \
  --exclude 'apps/desktop-tauri' \
  --exclude 'snapshots' \
  --exclude 'docs' \
  --exclude 'TODOs.md' \
  --exclude 'dsh-stack/docs' \
  --exclude 'dsh-stack/client' \
  --exclude 'website/.vitepress' \
  --exclude '**/tests' \
  --exclude '**/*.spec.ts' \
  --exclude '**/*.spec.tsx' \
  --exclude '**/*.e2e.ts' \
  --exclude '**/*.snapshot.ts' \
  "${REPO_ROOT}/" "${REMOTE_HOST}:${REMOTE_DIR}/src/"

# 3. Copy docker-compose.yml, tag previous image, build/recreate, version-tag, and prune old tags
echo "[deploy-cu] deploying Docker Compose stack on ${REMOTE_HOST}..."
ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${IMAGE_REPO}" "${NO_BUILD}" "${RETAIN_TAGS}" <<'REMOTE_UP'
set -euo pipefail
REMOTE_DIR="$1"
IMAGE_REPO="$2"
NO_BUILD="$3"
RETAIN_TAGS="$4"

cp "${REMOTE_DIR}/src/dsh-stack/server/docker-compose.yml" "${REMOTE_DIR}/docker-compose.yml"
cd "${REMOTE_DIR}"

# Snapshot the currently running image as :previous before any build or recreate
PREV_ID="$(docker inspect --format '{{.Image}}' dsh-server 2>/dev/null || true)"
if [[ -n "${PREV_ID}" ]]; then
  docker tag "${PREV_ID}" "${IMAGE_REPO}:previous"
  echo "[deploy-cu] tagged running image as ${IMAGE_REPO}:previous (${PREV_ID:7:12})"
  # Ensure :latest exists before --no-build when migrating from legacy dsh-server-dsh-server:latest
  if [[ "${NO_BUILD}" == "1" ]] && ! docker image inspect "${IMAGE_REPO}:latest" >/dev/null 2>&1; then
    docker tag "${PREV_ID}" "${IMAGE_REPO}:latest"
    echo "[deploy-cu] promoted running image to ${IMAGE_REPO}:latest for --no-build"
  fi
fi

if [[ "${NO_BUILD}" == "1" ]]; then
  docker compose up -d --no-build --force-recreate dsh-server
else
  DOCKER_BUILDKIT=1 docker compose up -d --build dsh-server
fi

NEW_ID="$(docker inspect --format '{{.Image}}' dsh-server 2>/dev/null || true)"
STAMP_TAG="v$(date -u +%Y%m%d-%H%M%S)"
if [[ -n "${NEW_ID}" ]]; then
  docker tag "${NEW_ID}" "${IMAGE_REPO}:${STAMP_TAG}"
  echo "[deploy-cu] tagged active image as ${IMAGE_REPO}:${STAMP_TAG} (${NEW_ID:7:12})"
fi

# Prune older timestamped dsh-server:v* tags beyond RETAIN_TAGS (never removes latest/previous/running)
ALL_V_TAGS="$(docker images "${IMAGE_REPO}" --format '{{.Tag}}' | grep '^v[0-9]\{8\}-[0-9]\{6\}$' | sort -r || true)"
KEEP_COUNT=0
while IFS= read -r tag; do
  [[ -n "${tag}" ]] || continue
  KEEP_COUNT=$((KEEP_COUNT + 1))
  if [[ "${KEEP_COUNT}" -gt "${RETAIN_TAGS}" ]]; then
    docker rmi "${IMAGE_REPO}:${tag}" >/dev/null 2>&1 || true
    echo "[deploy-cu] pruned old image tag ${IMAGE_REPO}:${tag}"
  fi
done <<< "${ALL_V_TAGS}"

echo "[deploy-cu] waiting for dsh-server healthcheck..."
for i in $(seq 1 40); do
  STATUS="$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' dsh-server 2>/dev/null || echo 'missing')"
  if [[ "${STATUS}" == "healthy" ]]; then
    echo "[deploy-cu] dsh-server is healthy!"
    docker ps --filter name=dsh-server --format 'table {{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}'
    exit 0
  fi
  if [[ "${STATUS}" == "exited" || "${STATUS}" == "dead" ]]; then
    echo "[deploy-cu] ERROR: dsh-server entered state ${STATUS}" >&2
    docker logs --tail 80 dsh-server >&2 || true
    exit 1
  fi
  sleep 2
done

echo "[deploy-cu] ERROR: timed out waiting for healthy status (last=${STATUS:-unknown})" >&2
docker logs --tail 80 dsh-server >&2 || true
exit 1
REMOTE_UP
