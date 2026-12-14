#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "${CLIENT_ROOT}/../.." && pwd)"
APP_DIR="${CLIENT_ROOT}/apps/dsh-app"
REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
SKIP_SERVER_SYNC=0
REBUILD_IMAGE=0

for arg in "$@"; do
  case "$arg" in
    --skip-server-sync) SKIP_SERVER_SYNC=1 ;;
    --rebuild-image) REBUILD_IMAGE=1 ;;
    *)
      echo "Usage: $0 [--skip-server-sync] [--rebuild-image]" >&2
      exit 2
      ;;
  esac
done

echo "[deploy-web-cu] compiling Tailwind CSS..."
node "${CLIENT_ROOT}/scripts/build-css.mjs"

echo "[deploy-web-cu] building dsh-app Web (WASM) release bundle via dx..."
(cd "${APP_DIR}" && dx build --web --release --no-default-features --features web --debug-symbols false --offline)

CARGO_TARGET_DIR_RESOLVED="${CARGO_TARGET_DIR:-$(cargo metadata --manifest-path "${CLIENT_ROOT}/Cargo.toml" --no-deps --format-version 1 | node -e 'const fs=require("fs"); console.log(JSON.parse(fs.readFileSync(0,"utf8")).target_directory)')}"
PUBLIC_DIR="$(find "${CARGO_TARGET_DIR_RESOLVED}/dx" -maxdepth 5 -type d -path '*/dsh-app/release/web/public' | head -n 1)"
if [[ -z "${PUBLIC_DIR}" || ! -f "${PUBLIC_DIR}/index.html" ]]; then
  echo "[deploy-web-cu] ERROR: built Web public/ directory not found under ${CARGO_TARGET_DIR_RESOLVED}/dx" >&2
  exit 1
fi
echo "[deploy-web-cu] copying root icons and PWA files into ${PUBLIC_DIR}..."
mkdir -p "${PUBLIC_DIR}/icons"
if [[ -f "${APP_DIR}/assets/icons/favicon.ico" ]]; then
  cp "${APP_DIR}/assets/icons/favicon.ico" "${PUBLIC_DIR}/favicon.ico"
fi
if [[ -f "${APP_DIR}/assets/icons/apple-touch-icon.png" ]]; then
  cp "${APP_DIR}/assets/icons/apple-touch-icon.png" "${PUBLIC_DIR}/apple-touch-icon.png"
fi
for icon_name in icon-192.png icon-512.png dsh-desktop.svg; do
  if [[ -f "${APP_DIR}/assets/icons/${icon_name}" ]]; then
    cp "${APP_DIR}/assets/icons/${icon_name}" "${PUBLIC_DIR}/icons/${icon_name}"
  fi
done
if [[ -f "${APP_DIR}/assets/pwa/manifest.webmanifest" ]]; then
  cp "${APP_DIR}/assets/pwa/manifest.webmanifest" "${PUBLIC_DIR}/manifest.webmanifest"
fi
if [[ -f "${APP_DIR}/assets/pwa/sw.js" ]]; then
  cp "${APP_DIR}/assets/pwa/sw.js" "${PUBLIC_DIR}/sw.js"
fi

echo "[deploy-web-cu] web bundle: ${PUBLIC_DIR}"
ls -lh "${PUBLIC_DIR}" "${PUBLIC_DIR}/assets"

echo "[deploy-web-cu] syncing static WASM bundle to ${REMOTE_HOST}:${REMOTE_DIR}/web-dist/..."
ssh "${REMOTE_HOST}" "mkdir -p '${REMOTE_DIR}/web-dist'"
rsync -az --delete "${PUBLIC_DIR}/" "${REMOTE_HOST}:${REMOTE_DIR}/web-dist/"

if [[ "$SKIP_SERVER_SYNC" -eq 0 ]]; then
  echo "[deploy-web-cu] syncing dsh-stack/server plugins & compose to ${REMOTE_HOST}:${REMOTE_DIR}..."
  rsync -az --delete \
    "${REPO_ROOT}/dsh-stack/server/" \
    "${REMOTE_HOST}:${REMOTE_DIR}/src/dsh-stack/server/"
  ssh "${REMOTE_HOST}" "bash -s" -- "${REMOTE_DIR}" "${REBUILD_IMAGE}" <<'REMOTE_UP'
set -euo pipefail
REMOTE_DIR="$1"
REBUILD_IMAGE="$2"
cp "${REMOTE_DIR}/src/dsh-stack/server/docker-compose.yml" "${REMOTE_DIR}/docker-compose.yml"
cd "${REMOTE_DIR}"
if [[ "${REBUILD_IMAGE}" -eq 1 ]]; then
  DOCKER_BUILDKIT=1 docker compose up -d --build
else
  if ! docker image inspect dsh-server:latest >/dev/null 2>&1; then
    CURR_ID="$(docker inspect --format '{{.Image}}' dsh-server 2>/dev/null || true)"
    [[ -n "${CURR_ID}" ]] && docker tag "${CURR_ID}" dsh-server:latest
  fi
  docker compose up -d --force-recreate --no-build
fi
for i in $(seq 1 40); do
  STATUS="$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' dsh-server 2>/dev/null || echo 'missing')"
  if [[ "${STATUS}" == "healthy" ]]; then
    echo "[deploy-web-cu] dsh-server is healthy!"
    docker logs --tail 10 dsh-server
    exit 0
  fi
  if [[ "${STATUS}" == "exited" || "${STATUS}" == "dead" ]]; then
    echo "[deploy-web-cu] ERROR: dsh-server entered state ${STATUS}" >&2
    docker logs --tail 60 dsh-server >&2 || true
    exit 1
  fi
  sleep 2
done
echo "[deploy-web-cu] ERROR: timed out waiting for healthy dsh-server" >&2
docker logs --tail 60 dsh-server >&2 || true
exit 1
REMOTE_UP
fi
