#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${CLIENT_ROOT}/apps/dsh-app"
DIST_DIR="${CLIENT_ROOT}/dist/ios"

BUNDLE_ID="dev.dshstack.desktop"
MODE="release"
CHECK_ONLY=0
BUILD_ONLY=0
SKIP_BUILD=0
LAUNCH_AFTER=1
DEVICE_QUERY="${DSH_IOS_DEVICE:-}"
SIGN_IDENTITY="${DSH_IOS_SIGN_IDENTITY:-}"
PROVISIONING_PROFILE="${DSH_IOS_PROVISIONING_PROFILE:-}"

usage() {
  cat <<'EOF'
Usage: run-ios-device.sh [OPTIONS]

Build, sign, and install DSH Desktop onto a physical iOS device (aarch64-apple-ios).

Options:
  --check-only                   Inspect Xcode, Rust target, physical devices, and signing identities
  --build-only                   Compile the aarch64-apple-ios .app bundle without installing
  --debug                        Build debug profile instead of release
  --release                      Build release profile (default)
  --skip-build                   Skip CSS & dx build and reuse existing built .app bundle
  --no-launch                    Install only; do not auto-launch after installation
  --device <udid-or-name>        Target physical iOS device UDID or name
  --sign-identity <identity>     Apple Development signing identity (auto-detected if unique)
  --provisioning-profile <path>  Path to .mobileprovision file to embed before signing
  --bundle-id <id>               Bundle identifier (default: dev.dshstack.desktop)
  -h, --help                     Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check-only) CHECK_ONLY=1; shift ;;
    --build-only) BUILD_ONLY=1; shift ;;
    --debug) MODE="debug"; shift ;;
    --release) MODE="release"; shift ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --no-launch) LAUNCH_AFTER=0; shift ;;
    --device) DEVICE_QUERY="${2:-}"; shift 2 ;;
    --sign-identity) SIGN_IDENTITY="${2:-}"; shift 2 ;;
    --provisioning-profile) PROVISIONING_PROFILE="${2:-}"; shift 2 ;;
    --bundle-id) BUNDLE_ID="${2:-}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "[run-ios-device] ERROR: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

print_signing_guide() {
  cat <<EOF

[run-ios-device] Physical iOS signing guide / iPhone 真机签名指引:
  Option A — Free Personal Apple ID (7-day signing via Xcode, zero paid fee):
    1. Open Xcode -> Settings -> Accounts -> add your Apple ID (Personal Team).
    2. Create a tiny blank iOS App project in Xcode with Bundle ID "${BUNDLE_ID}"
       (or your own reverse-DNS ID) and select your connected iPhone once -> Xcode
       automatically generates an "Apple Development" certificate and .mobileprovision.
    3. Re-run:
         bash dsh-stack/client/scripts/run-ios-device.sh --check-only
         bash dsh-stack/client/scripts/run-ios-device.sh --provisioning-profile <path>.mobileprovision
    4. On iPhone: Settings -> General -> VPN & Device Management -> trust your Apple ID.

  Option B — Zero-certificate daily iPhone workflow (recommended when no Apple cert):
    Open your DSH Server HTTPS URL (e.g. https://dsh.example.com) in iOS Safari -> Share -> Add to Home Screen.
    Supports standalone full-screen mode, safe-area bottom nav, and standard iOS 16.4+ Web Push.
EOF
}

HAS_XCODE=0
HAS_DEVICECTL=0
HAS_RUST_TARGET=0
HAS_DX=0

command -v xcodebuild >/dev/null 2>&1 && HAS_XCODE=1
xcrun devicectl --version >/dev/null 2>&1 && HAS_DEVICECTL=1
rustup target list --installed 2>/dev/null | grep -qx "aarch64-apple-ios" && HAS_RUST_TARGET=1
command -v dx >/dev/null 2>&1 && HAS_DX=1

# Detect Apple Development signing identities in login keychain
DEV_IDENTITIES=()
while IFS= read -r line; do
  [[ -n "$line" ]] && DEV_IDENTITIES+=("$line")
done < <(security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '/Apple Development:|iPhone Developer:/ { print $2 }' || true)

if [[ -z "${SIGN_IDENTITY}" && "${#DEV_IDENTITIES[@]}" -eq 1 ]]; then
  SIGN_IDENTITY="${DEV_IDENTITIES[0]}"
fi

# Detect connected/paired physical iOS devices via devicectl JSON
DEVICE_JSON="$(mktemp "${TMPDIR:-/tmp}/dsh-ios-devices.XXXXXX.json")"
trap 'rm -f "${DEVICE_JSON}"' EXIT

PHYSICAL_DEVICES_SUMMARY=""
SELECTED_UDID=""
SELECTED_NAME=""
if [[ "${HAS_DEVICECTL}" -eq 1 ]]; then
  if xcrun devicectl list devices --json-output "${DEVICE_JSON}" >/dev/null 2>&1; then
    read -r SELECTED_UDID SELECTED_NAME <<< "$(node -e '
      const fs = require("fs");
      const query = (process.argv[2] || "").trim().toLowerCase();
      const data = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
      const devices = (data.result && data.result.devices) || [];
      const physical = devices.filter((d) => {
        const reality = d.hardwareProperties && d.hardwareProperties.reality;
        const platform = d.hardwareProperties && d.hardwareProperties.platform;
        return reality === "physical" && (!platform || /iOS|iPadOS/i.test(platform));
      });
      if (physical.length === 0) process.exit(0);
      let pick = null;
      if (query) {
        pick = physical.find((d) => {
          const udid = String((d.hardwareProperties && d.hardwareProperties.udid) || d.identifier || "").toLowerCase();
          const name = String((d.deviceProperties && d.deviceProperties.name) || "").toLowerCase();
          return udid === query || name.includes(query);
        });
      }
      if (!pick) {
        pick = physical.find((d) => (d.connectionProperties && d.connectionProperties.tunnelState) === "connected") || physical[0];
      }
      const id = (pick.hardwareProperties && pick.hardwareProperties.udid) || pick.identifier || "";
      const name = (pick.deviceProperties && pick.deviceProperties.name) || "iOS Device";
      console.log(id + "\t" + name);
    ' "${DEVICE_JSON}" "${DEVICE_QUERY}" || true)"

    PHYSICAL_DEVICES_SUMMARY="$(node -e '
      const fs = require("fs");
      const data = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
      const devices = ((data.result && data.result.devices) || []).filter((d) => d.hardwareProperties && d.hardwareProperties.reality === "physical");
      if (devices.length === 0) {
        console.log("<none>");
      } else {
        for (const d of devices) {
          const name = (d.deviceProperties && d.deviceProperties.name) || "Unknown";
          const udid = (d.hardwareProperties && d.hardwareProperties.udid) || d.identifier || "";
          const pairing = (d.connectionProperties && d.connectionProperties.pairingState) || "unknown";
          const model = (d.hardwareProperties && d.hardwareProperties.marketingName) || "";
          console.log(`${name} [${model}] (${udid}, ${pairing})`);
        }
      }
    ' "${DEVICE_JSON}" || echo "<unavailable>")"
  fi
fi

# Auto-locate matching provisioning profile if none specified
if [[ -z "${PROVISIONING_PROFILE}" ]]; then
  for dir in "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles" "$HOME/Library/MobileDevice/Provisioning Profiles"; do
    if [[ -d "$dir" ]]; then
      for prof in "$dir"/*.mobileprovision; do
        [[ -f "$prof" ]] || continue
        if grep -a -q "${BUNDLE_ID}" "$prof" 2>/dev/null; then
          PROVISIONING_PROFILE="$prof"
          break 2
        fi
      done
    fi
  done
fi

echo "[run-ios-device] environment check:"
echo "  xcodebuild            = $( [[ $HAS_XCODE -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  xcrun devicectl       = $( [[ $HAS_DEVICECTL -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  rust aarch64-apple-ios= $( [[ $HAS_RUST_TARGET -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  dioxus-cli (dx)       = $( [[ $HAS_DX -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  signing identities    = ${#DEV_IDENTITIES[@]} (${SIGN_IDENTITY:-<none>})"
echo "  provisioning profile  = ${PROVISIONING_PROFILE:-<none>}"
echo "  physical devices:"
while IFS= read -r dline; do
  echo "    - ${dline}"
done <<< "${PHYSICAL_DEVICES_SUMMARY:-<none>}"

MISSING_TOOLING=0
if [[ $HAS_XCODE -eq 0 || $HAS_DEVICECTL -eq 0 ]]; then
  echo "[run-ios-device] ERROR: Xcode command-line tools / devicectl required." >&2
  MISSING_TOOLING=1
fi
if [[ $HAS_RUST_TARGET -eq 0 ]]; then
  echo "[run-ios-device] ERROR: missing Rust target aarch64-apple-ios (run: rustup target add aarch64-apple-ios)." >&2
  MISSING_TOOLING=1
fi
if [[ $HAS_DX -eq 0 ]]; then
  echo "[run-ios-device] ERROR: dioxus-cli (dx) not found in PATH." >&2
  MISSING_TOOLING=1
fi

if [[ "${CHECK_ONLY}" -eq 1 ]]; then
  if [[ -z "${SIGN_IDENTITY}" || -z "${PROVISIONING_PROFILE}" ]]; then
    print_signing_guide
  fi
  if [[ "${MISSING_TOOLING}" -ne 0 ]]; then
    exit 1
  fi
  echo "[run-ios-device] toolchain check complete."
  exit 0
fi

if [[ "${MISSING_TOOLING}" -ne 0 ]]; then
  exit 1
fi

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "[run-ios-device] compiling Tailwind CSS..."
  node "${CLIENT_ROOT}/scripts/build-css.mjs"

  BUILD_ARGS=(
    build --ios --device
    --target aarch64-apple-ios
    --no-default-features
    --features mobile
    --offline
  )
  if [[ "${MODE}" == "release" ]]; then
    BUILD_ARGS+=(--release)
  fi
  echo "[run-ios-device] building aarch64-apple-ios bundle (${MODE}) via dx..."
  (cd "${APP_DIR}" && dx "${BUILD_ARGS[@]}")
fi

CARGO_TARGET_DIR_RESOLVED="${CARGO_TARGET_DIR:-$(cargo metadata --manifest-path "${CLIENT_ROOT}/Cargo.toml" --no-deps --format-version 1 | node -e 'const fs=require("fs"); console.log(JSON.parse(fs.readFileSync(0,"utf8")).target_directory)')}"
APP_PATH="$(find "${CARGO_TARGET_DIR_RESOLVED}/dx" -maxdepth 6 -type d -path "*/dsh-app/${MODE}/ios/*.app" 2>/dev/null | head -n 1 || true)"
if [[ -z "${APP_PATH}" || ! -d "${APP_PATH}" ]]; then
  echo "[run-ios-device] ERROR: built iOS device .app bundle not found under ${CARGO_TARGET_DIR_RESOLVED}/dx" >&2
  exit 1
fi

mkdir -p "${DIST_DIR}"
OUT_APP="${DIST_DIR}/DSH Desktop (${MODE}-arm64).app"
rm -rf "${OUT_APP}"
cp -R "${APP_PATH}" "${OUT_APP}"
echo "[run-ios-device] staged device bundle: ${OUT_APP}"

if [[ -n "${SIGN_IDENTITY}" && -n "${PROVISIONING_PROFILE}" && -f "${PROVISIONING_PROFILE}" ]]; then
  echo "[run-ios-device] embedding provisioning profile and signing with '${SIGN_IDENTITY}'..."
  cp "${PROVISIONING_PROFILE}" "${OUT_APP}/embedded.mobileprovision"
  ENTITLEMENTS_PLIST="$(mktemp "${TMPDIR:-/tmp}/dsh-ios-entitlements.XXXXXX.plist")"
  trap 'rm -f "${DEVICE_JSON}" "${ENTITLEMENTS_PLIST}"' EXIT
  security cms -D -i "${PROVISIONING_PROFILE}" | plutil -extract Entitlements xml1 -o "${ENTITLEMENTS_PLIST}" -
  codesign --force --deep --sign "${SIGN_IDENTITY}" --entitlements "${ENTITLEMENTS_PLIST}" "${OUT_APP}"
  codesign --verify --deep --strict "${OUT_APP}"
  echo "[run-ios-device] signature verified."
elif [[ "${BUILD_ONLY}" -eq 1 ]]; then
  echo "[run-ios-device] built unsigned arm64 device bundle (--build-only)."
  print_signing_guide
  exit 0
else
  echo "[run-ios-device] ERROR: Apple Development signing identity and .mobileprovision are required to install onto a physical iPhone." >&2
  print_signing_guide
  exit 1
fi

if [[ "${BUILD_ONLY}" -eq 1 ]]; then
  exit 0
fi

if [[ -z "${SELECTED_UDID}" ]]; then
  echo "[run-ios-device] ERROR: no connected physical iOS device detected. Connect iPhone via USB/Wi-Fi and unlock." >&2
  exit 1
fi

echo "[run-ios-device] installing onto ${SELECTED_NAME} (${SELECTED_UDID})..."
xcrun devicectl device install app --device "${SELECTED_UDID}" "${OUT_APP}"

if [[ "${LAUNCH_AFTER}" -eq 1 ]]; then
  echo "[run-ios-device] launching ${BUNDLE_ID} on ${SELECTED_NAME}..."
  xcrun devicectl device process launch --device "${SELECTED_UDID}" "${BUNDLE_ID}"
fi
