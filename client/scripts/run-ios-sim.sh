#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${CLIENT_ROOT}/apps/dsh-app"
BUNDLE_ID="dev.dshstack.desktop"
SKIP_BUILD=0
HEADLESS=0
SCREENSHOT_PATH=""
TARGET_URL="${DSH_DEFAULT_BASE_URL:-https://dsh.example.com}"
REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
SIM_UDID="${DSH_IOS_SIM_UDID:-}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --headless)
      HEADLESS=1
      shift
      ;;
    --screenshot)
      SCREENSHOT_PATH="${2:-}"
      HEADLESS=1
      shift 2
      ;;
    --udid)
      SIM_UDID="${2:-}"
      shift 2
      ;;
    *)
      echo "Usage: $0 [--skip-build] [--headless] [--screenshot <png>] [--udid <sim-udid>]" >&2
      exit 2
      ;;
  esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "[run-ios-sim] compiling Tailwind CSS..."
  node "${CLIENT_ROOT}/scripts/build-css.mjs"
  echo "[run-ios-sim] building iOS Simulator bundle via dx..."
  (cd "${APP_DIR}" && dx build --ios --no-default-features --features mobile --offline)
fi

CARGO_TARGET_DIR_RESOLVED="${CARGO_TARGET_DIR:-$(cargo metadata --manifest-path "${CLIENT_ROOT}/Cargo.toml" --no-deps --format-version 1 | node -e 'const fs=require("fs"); console.log(JSON.parse(fs.readFileSync(0,"utf8")).target_directory)')}"
APP_PATH="$(find "${CARGO_TARGET_DIR_RESOLVED}/dx" -maxdepth 5 -type d -path '*/dsh-app/debug/ios/*.app' | head -n 1)"
if [[ -z "${APP_PATH}" || ! -d "${APP_PATH}" ]]; then
  echo "[run-ios-sim] ERROR: built iOS .app bundle not found under ${CARGO_TARGET_DIR_RESOLVED}/dx" >&2
  exit 1
fi
echo "[run-ios-sim] app bundle: ${APP_PATH}"

if [[ -z "${SIM_UDID}" ]]; then
  SIM_UDID="$(xcrun simctl list devices available -j | node -e '
    const fs = require("fs");
    const path = require("path");
    const home = process.env.HOME || "";
    const data = JSON.parse(fs.readFileSync(0, "utf8"));
    const all = Object.values(data.devices || {})
      .flat()
      .filter(d => d.isAvailable && fs.existsSync(path.join(home, "Library/Developer/CoreSimulator/Devices", d.udid, "data")));
    const booted = all.find(d => d.state === "Booted");
    const dshSim = all.find(d => d.name === "DSH Desktop iPhone" || d.name === "DSH Studio iPhone");
    const iphone = all.find(d => /iPhone/i.test(d.name));
    const pick = booted || dshSim || iphone || all[0];
    if (pick) console.log(pick.udid);
  ')"
fi
if [[ -z "${SIM_UDID}" ]]; then
  read -r RUNTIME_ID DEVICE_TYPE <<< "$(xcrun simctl list runtimes -j | node -e '
    const fs = require("fs");
    const data = JSON.parse(fs.readFileSync(0, "utf8"));
    const ios = (data.runtimes || []).filter(r => r.isAvailable && /iOS/i.test(r.name) && Array.isArray(r.supportedDeviceTypes) && r.supportedDeviceTypes.length > 0);
    const latest = ios[ios.length - 1];
    if (!latest) process.exit(0);
    const iphones = latest.supportedDeviceTypes.filter(t => /iPhone/i.test(t.name));
    const pick = iphones.find(t => /Pro$/i.test(t.name)) || iphones[0] || latest.supportedDeviceTypes[0];
    console.log(latest.identifier, pick.identifier);
  ')"
  if [[ -z "${RUNTIME_ID}" || -z "${DEVICE_TYPE}" ]]; then
    echo "[run-ios-sim] ERROR: no available iOS Simulator runtime/device pair found" >&2
    exit 1
  fi
  echo "[run-ios-sim] creating fresh simulator (DSH Desktop iPhone, ${DEVICE_TYPE}, ${RUNTIME_ID})..."
  SIM_UDID="$(xcrun simctl create "DSH Desktop iPhone" "${DEVICE_TYPE}" "${RUNTIME_ID}")"
fi
echo "[run-ios-sim] simulator UDID: ${SIM_UDID}"

xcrun simctl boot "${SIM_UDID}" >/dev/null 2>&1 || true
xcrun simctl bootstatus "${SIM_UDID}" -b >/dev/null

if [[ "$HEADLESS" -eq 0 ]]; then
  open -a Simulator --args -CurrentDeviceUDID "${SIM_UDID}" >/dev/null 2>&1 || true
fi

TOKEN="${DSH_DEFAULT_API_TOKEN:-}"
if [[ -z "${TOKEN}" ]]; then
  TOKEN="$(ssh "${REMOTE_HOST}" "awk -F= '/^DSH_API_TOKEN=/{print substr(\$0, index(\$0, \"=\") + 1)}' /data/dsh-server/.env" 2>/dev/null || true)"
fi

# Forward macOS system HTTP(S) proxy (e.g. local proxy on 127.0.0.1:7890) into Simulator child env.
HOST_PROXY="${HTTPS_PROXY:-${https_proxy:-}}"
if [[ -z "${HOST_PROXY}" ]]; then
  HOST_PROXY="$(scutil --proxy 2>/dev/null | awk '
    /HTTPSEnable : 1/ { https_on = 1 }
    /HTTPSProxy :/ { https_host = $3 }
    /HTTPSPort :/ { https_port = $3 }
    /HTTPEnable : 1/ { http_on = 1 }
    /HTTPProxy :/ { http_host = $3 }
    /HTTPPort :/ { http_port = $3 }
    END {
      if (https_on && https_host != "" && https_port != "") printf "http://%s:%s", https_host, https_port;
      else if (http_on && http_host != "" && http_port != "") printf "http://%s:%s", http_host, http_port;
    }
  ')"
fi

echo "[run-ios-sim] installing ${BUNDLE_ID}..."
xcrun simctl install "${SIM_UDID}" "${APP_PATH}"

echo "[run-ios-sim] launching ${BUNDLE_ID} -> ${TARGET_URL}"
ENV_ARGS=(
  "SIMCTL_CHILD_DSH_DEFAULT_BASE_URL=${TARGET_URL}"
)
if [[ -n "${TOKEN}" ]]; then
  ENV_ARGS+=("SIMCTL_CHILD_DSH_DEFAULT_API_TOKEN=${TOKEN}")
fi
if [[ -n "${HOST_PROXY}" ]]; then
  echo "[run-ios-sim] forwarding host proxy into simulator: ${HOST_PROXY}"
  ENV_ARGS+=("SIMCTL_CHILD_HTTPS_PROXY=${HOST_PROXY}" "SIMCTL_CHILD_HTTP_PROXY=${HOST_PROXY}")
fi

env "${ENV_ARGS[@]}" xcrun simctl launch --terminate-running-process "${SIM_UDID}" "${BUNDLE_ID}"

if [[ -n "${SCREENSHOT_PATH}" ]]; then
  mkdir -p "$(dirname "${SCREENSHOT_PATH}")"
  # Allow WKWebView + auto-connect to settle before capturing.
  sleep 8
  if ! xcrun simctl io "${SIM_UDID}" screenshot "${SCREENSHOT_PATH}" 2>/dev/null; then
    xcrun simctl io "${SIM_UDID}" screenshot --display=1 "${SCREENSHOT_PATH}"
  fi
  echo "[run-ios-sim] captured screenshot: ${SCREENSHOT_PATH}"
fi
