#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${CLIENT_ROOT}/apps/dsh-app"
DIST_DIR="${CLIENT_ROOT}/dist/ios"

BUNDLE_ID="${DSH_IOS_BUNDLE_ID:-dev.dshstack.desktop}"
DISPLAY_NAME="${DSH_IOS_DISPLAY_NAME:-DSH}"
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

Build, sign, and install DSH onto a physical iOS device (aarch64-apple-ios).

Options:
  --check-only                   Inspect Xcode, Rust target, physical devices, and signing profiles
  --build-only                   Compile (and sign if profile available) arm64 .app without installing
  --debug                        Build debug profile instead of release
  --release                      Build release profile (default)
  --skip-build                   Skip CSS & dx build and reuse existing built .app bundle
  --no-launch                    Install only; do not auto-launch after installation
  --device <udid-or-name>        Target physical iOS device UDID or name
  --sign-identity <identity>     Apple Development signing identity name or SHA-1 (auto-matched from profile)
  --provisioning-profile <path>  Path to .mobileprovision file to embed before signing
  --bundle-id <id>               Bundle identifier (default: dev.dshstack.desktop)
  --display-name <name>          Home-screen CFBundleDisplayName (default: DSH)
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
    --display-name) DISPLAY_NAME="${2:-}"; shift 2 ;;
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
  Option A — Free Personal Apple ID (7-day signing) or Paid Apple Developer Program (1-year wildcard):
    1. Open Xcode -> Settings -> Accounts -> sign in with your Apple ID.
    2. Create/open a blank iOS App project in Xcode with Bundle ID "${BUNDLE_ID}"
       (or use your paid Team's wildcard profile) and select your connected iPhone once ->
       Xcode automatically generates an "Apple Development" certificate and .mobileprovision.
    3. Re-run:
         bash dsh-stack/client/scripts/run-ios-device.sh --check-only
         bash dsh-stack/client/scripts/run-ios-device.sh
    4. On iPhone: Settings -> Privacy & Security -> Developer Mode (enable) and
       Settings -> General -> VPN & Device Management -> trust your Apple Developer profile if prompted.

  Option B — Zero-certificate daily iPhone workflow (recommended when no Apple cert):
    Open your DSH Server HTTPS URL (e.g. https://dsh.example.com) in iOS Safari -> Share -> Add to Home Screen.
    Supports standalone full-screen mode, safe-area bottom nav, and standard iOS 16.4+ Web Push.
EOF
}

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/dsh-ios-device.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

HAS_XCODE=0
HAS_DEVICECTL=0
HAS_RUST_TARGET=0
HAS_DX=0
HAS_PYTHON3=0

command -v xcodebuild >/dev/null 2>&1 && HAS_XCODE=1
xcrun devicectl --version >/dev/null 2>&1 && HAS_DEVICECTL=1
rustup target list --installed 2>/dev/null | grep -qx "aarch64-apple-ios" && HAS_RUST_TARGET=1
command -v dx >/dev/null 2>&1 && HAS_DX=1
command -v python3 >/dev/null 2>&1 && HAS_PYTHON3=1

# Detect connected/paired physical iOS devices via devicectl JSON.
DEVICE_JSON="${WORK_DIR}/devices.json"
PHYSICAL_DEVICES_SUMMARY=""
SELECTED_UDID=""
SELECTED_NAME=""
if [[ "${HAS_DEVICECTL}" -eq 1 ]]; then
  if xcrun devicectl list devices --json-output "${DEVICE_JSON}" >/dev/null 2>&1; then
    {
      IFS= read -r SELECTED_UDID || true
      IFS= read -r SELECTED_NAME || true
    } < <(node -e '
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
        pick =
          physical.find((d) => (d.connectionProperties && d.connectionProperties.tunnelState) === "connected") ||
          physical.find((d) => (d.connectionProperties && d.connectionProperties.pairingState) === "paired") ||
          physical[0];
      }
      const id = (pick.hardwareProperties && pick.hardwareProperties.udid) || pick.identifier || "";
      const name = (pick.deviceProperties && pick.deviceProperties.name) || "iOS Device";
      console.log(id + "\n" + name);
    ' "${DEVICE_JSON}" "${DEVICE_QUERY}" || true)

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

# Collect valid codesigning identities from Keychain and auto-match with non-expired
# exact or wildcard .mobileprovision profiles (matched by DeveloperCertificates SHA-1 + device UDID).
IDENTITIES_TXT="${WORK_DIR}/identities.txt"
security find-identity -v -p codesigning 2>/dev/null > "${IDENTITIES_TXT}" || true

SIGN_MATCH_JSON="${WORK_DIR}/sign-match.json"
RESOLVED_SIGN_HASH=""
RESOLVED_SIGN_NAME=""
RESOLVED_PROFILE_PATH=""
RESOLVED_PROFILE_NAME=""
RESOLVED_PROFILE_APPID=""
RESOLVED_PROFILE_EXPIRY=""
DEV_IDENTITY_COUNT="0"

if [[ "${HAS_PYTHON3}" -eq 1 ]]; then
  python3 - "${IDENTITIES_TXT}" "${BUNDLE_ID}" "${SELECTED_UDID}" "${SIGN_IDENTITY}" "${PROVISIONING_PROFILE}" > "${SIGN_MATCH_JSON}" <<'PYEOF'
import datetime
import glob
import hashlib
import json
import os
import plistlib
import re
import subprocess
import sys

identities_path, bundle_id, device_udid, requested_identity, explicit_profile = sys.argv[1:6]

identities = []
with open(identities_path, "r", encoding="utf-8", errors="ignore") as f:
    for line in f:
        m = re.search(r'\)\s+([0-9A-Fa-f]{40})\s+"([^"]+)"', line)
        if m:
            identities.append((m.group(1).upper(), m.group(2)))

dev_identities = [
    (h, n) for (h, n) in identities
    if n.startswith("Apple Development:") or n.startswith("iPhone Developer:")
]
id_by_hash = {h: n for (h, n) in identities}

def identity_matches_request(cert_hash, cert_name):
    if not requested_identity:
        return True
    req = requested_identity.strip()
    return cert_hash.upper() == req.upper() or req in cert_name

if explicit_profile:
    candidates = [explicit_profile] if os.path.isfile(explicit_profile) else []
else:
    search_dirs = [
        os.path.expanduser("~/Library/Developer/Xcode/UserData/Provisioning Profiles"),
        os.path.expanduser("~/Library/MobileDevice/Provisioning Profiles"),
    ]
    candidates = []
    for d in search_dirs:
        if os.path.isdir(d):
            candidates.extend(glob.glob(os.path.join(d, "*.mobileprovision")))

now_utc = datetime.datetime.now(datetime.timezone.utc)
best = None

for path in candidates:
    proc = subprocess.run(
        ["security", "cms", "-D", "-i", path],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    if proc.returncode != 0 or not proc.stdout:
        continue
    try:
        plist = plistlib.loads(proc.stdout)
    except Exception:
        continue

    exp = plist.get("ExpirationDate")
    if isinstance(exp, datetime.datetime):
        exp_utc = exp.replace(tzinfo=datetime.timezone.utc) if exp.tzinfo is None else exp.astimezone(datetime.timezone.utc)
        if exp_utc <= now_utc:
            continue
        exp_ts = exp_utc.timestamp()
        exp_iso = exp_utc.strftime("%Y-%m-%d")
    else:
        exp_ts = 0.0
        exp_iso = "unknown"

    ent = plist.get("Entitlements") or {}
    app_id = str(ent.get("application-identifier") or "")
    if "." not in app_id:
        continue
    _, pattern = app_id.split(".", 1)
    if pattern == bundle_id:
        app_rank = 3
    elif pattern.endswith(".*") and bundle_id.startswith(pattern[:-1]):
        app_rank = 2
    elif pattern == "*":
        app_rank = 1
    else:
        continue

    provisions_all = bool(plist.get("ProvisionsAllDevices", False))
    devices = [str(d) for d in (plist.get("ProvisionedDevices") or [])]
    if device_udid:
        if not provisions_all and device_udid not in devices:
            continue
        device_rank = 1
    else:
        device_rank = 1 if (provisions_all or len(devices) > 0) else 0

    matched_cert = None
    for cert_der in (plist.get("DeveloperCertificates") or []):
        if not isinstance(cert_der, (bytes, bytearray)):
            continue
        sha1 = hashlib.sha1(cert_der).hexdigest().upper()
        if sha1 in id_by_hash and identity_matches_request(sha1, id_by_hash[sha1]):
            matched_cert = (sha1, id_by_hash[sha1])
            break

    if matched_cert is None:
        continue

    score = (device_rank, app_rank, exp_ts)
    if best is None or score > best[0]:
        best = (
            score,
            {
                "profile_path": path,
                "profile_name": str(plist.get("Name") or os.path.basename(path)),
                "app_id": app_id,
                "expiry": exp_iso,
                "sign_hash": matched_cert[0],
                "sign_name": matched_cert[1],
            },
        )

out = {
    "dev_identity_count": len(dev_identities),
    "match": best[1] if best else None,
}
print(json.dumps(out))
PYEOF

  {
    IFS= read -r DEV_IDENTITY_COUNT || true
    IFS= read -r RESOLVED_SIGN_HASH || true
    IFS= read -r RESOLVED_SIGN_NAME || true
    IFS= read -r RESOLVED_PROFILE_PATH || true
    IFS= read -r RESOLVED_PROFILE_NAME || true
    IFS= read -r RESOLVED_PROFILE_APPID || true
    IFS= read -r RESOLVED_PROFILE_EXPIRY || true
  } < <(python3 - "${SIGN_MATCH_JSON}" <<'PYEOF'
import json, sys
with open(sys.argv[1], "r", encoding="utf-8") as f:
    data = json.load(f)
m = data.get("match") or {}
fields = [
    str(data.get("dev_identity_count", 0)),
    m.get("sign_hash", ""),
    m.get("sign_name", ""),
    m.get("profile_path", ""),
    m.get("profile_name", ""),
    m.get("app_id", ""),
    m.get("expiry", ""),
]
print("\n".join(fields))
PYEOF
  )
fi

echo "[run-ios-device] environment check:"
echo "  xcodebuild            = $( [[ $HAS_XCODE -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  xcrun devicectl       = $( [[ $HAS_DEVICECTL -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  rust aarch64-apple-ios= $( [[ $HAS_RUST_TARGET -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  dioxus-cli (dx)       = $( [[ $HAS_DX -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  python3               = $( [[ $HAS_PYTHON3 -eq 1 ]] && echo 'ok' || echo '<missing>' )"
echo "  bundle id / name      = ${BUNDLE_ID} (${DISPLAY_NAME})"
echo "  signing identities    = ${DEV_IDENTITY_COUNT} (${RESOLVED_SIGN_NAME:-<none>})"
if [[ -n "${RESOLVED_PROFILE_PATH}" ]]; then
  echo "  provisioning profile  = ${RESOLVED_PROFILE_NAME} [${RESOLVED_PROFILE_APPID}, exp ${RESOLVED_PROFILE_EXPIRY}]"
  echo "    path: ${RESOLVED_PROFILE_PATH}"
else
  echo "  provisioning profile  = <none>"
fi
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
if [[ $HAS_PYTHON3 -eq 0 ]]; then
  echo "[run-ios-device] ERROR: python3 is required for plist & entitlement processing." >&2
  MISSING_TOOLING=1
fi

if [[ "${CHECK_ONLY}" -eq 1 ]]; then
  if [[ -z "${RESOLVED_SIGN_HASH}" || -z "${RESOLVED_PROFILE_PATH}" ]]; then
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
OUT_APP="${DIST_DIR}/DSH-iOS-${MODE}-arm64.app"
rm -rf "${OUT_APP}"
ditto "${APP_PATH}" "${OUT_APP}"
echo "[run-ios-device] staged device bundle: ${OUT_APP}"

# Generate full-bleed opaque iOS AppIcon asset catalog (no transparent corners for iOS squircle mask).
ICON_SVG="${APP_DIR}/assets/icons/dsh-desktop.svg"
ICON_PNG_FALLBACK="${APP_DIR}/assets/icons/icon-1024.png"
IOS_ICON_1024="${WORK_DIR}/ios-icon-1024.png"
ICON_PARTIAL_PLIST="${WORK_DIR}/icon-partial.plist"

if [[ -f "${ICON_SVG}" ]] && command -v rsvg-convert >/dev/null 2>&1; then
  IOS_ICON_SVG="${WORK_DIR}/ios-icon.svg"
  python3 - "${ICON_SVG}" "${IOS_ICON_SVG}" <<'PYEOF'
import re, sys
with open(sys.argv[1], "r", encoding="utf-8") as f:
    svg = f.read()
# Convert macOS squircle with transparent 64px margin into a full-bleed square for iOS SpringBoard masking.
svg = re.sub(
    r'<rect\s+x="64"\s+y="64"\s+width="896"\s+height="896"\s+rx="206"\s+fill="url\(#bg-grad\)"\s*/>',
    '<rect x="0" y="0" width="1024" height="1024" fill="url(#bg-grad)"/>',
    svg,
)
svg = re.sub(
    r'<rect\s+x="64"\s+y="64"\s+width="896"\s+height="896"\s+rx="206"\s+fill="url\(#glow-grad\)"\s*/>',
    '<rect x="0" y="0" width="1024" height="1024" fill="url(#glow-grad)"/>',
    svg,
)
svg = re.sub(
    r'<rect\s+x="74"\s+y="74"\s+width="876"\s+height="876"\s+rx="196"[^>]*/>',
    '',
    svg,
)
with open(sys.argv[2], "w", encoding="utf-8") as f:
    f.write(svg)
PYEOF
  rsvg-convert -w 1024 -h 1024 "${IOS_ICON_SVG}" -o "${IOS_ICON_1024}"
elif [[ -f "${ICON_PNG_FALLBACK}" ]]; then
  cp "${ICON_PNG_FALLBACK}" "${IOS_ICON_1024}"
fi
if [[ -f "${IOS_ICON_1024}" ]] && command -v magick >/dev/null 2>&1; then
  magick "${IOS_ICON_1024}" -background "#0F172A" -alpha remove -alpha off "${IOS_ICON_1024}"
fi

if [[ -f "${IOS_ICON_1024}" ]] && xcrun --find actool >/dev/null 2>&1; then
  echo "[run-ios-device] compiling iOS AppIcon asset catalog via actool..."
  XCASSETS_DIR="${WORK_DIR}/Assets.xcassets"
  APPICON_DIR="${XCASSETS_DIR}/AppIcon.appiconset"
  mkdir -p "${APPICON_DIR}"
  cp "${IOS_ICON_1024}" "${APPICON_DIR}/AppIcon-1024.png"
  cat > "${XCASSETS_DIR}/Contents.json" <<'JSON'
{
  "info": {
    "author": "xcode",
    "version": 1
  }
}
JSON
  cat > "${APPICON_DIR}/Contents.json" <<'JSON'
{
  "images": [
    {
      "filename": "AppIcon-1024.png",
      "idiom": "universal",
      "platform": "ios",
      "size": "1024x1024"
    }
  ],
  "info": {
    "author": "xcode",
    "version": 1
  }
}
JSON
  xcrun actool \
    --compile "${OUT_APP}" \
    --platform iphoneos \
    --minimum-deployment-target 16.0 \
    --target-device iphone \
    --target-device ipad \
    --app-icon AppIcon \
    --output-partial-info-plist "${ICON_PARTIAL_PLIST}" \
    "${XCASSETS_DIR}" >/dev/null
fi

# Normalize Info.plist for physical iOS installation (Bundle ID, display name, icons,
# full-resolution UILaunchScreen, device family, and iOS 27 DshSceneDelegate).
echo "[run-ios-device] normalizing Info.plist (${BUNDLE_ID}, '${DISPLAY_NAME}')..."
python3 - "${OUT_APP}/Info.plist" "${BUNDLE_ID}" "${DISPLAY_NAME}" "${ICON_PARTIAL_PLIST}" <<'PYEOF'
import os, plistlib, sys

plist_path, bundle_id, display_name, icon_partial_path = sys.argv[1:5]
with open(plist_path, "rb") as f:
    info = plistlib.load(f)

info["CFBundleIdentifier"] = bundle_id
info["CFBundleDisplayName"] = display_name
info["CFBundleName"] = display_name
info["CFBundleSupportedPlatforms"] = ["iPhoneOS"]
info["LSRequiresIPhoneOS"] = True
info.setdefault("UIDeviceFamily", [1, 2])
info.setdefault("UILaunchScreen", {})
# Drop dangling LaunchScreen storyboard reference when no compiled storyboard exists in the bundle.
if info.get("UILaunchStoryboardName") == "LaunchScreen" and not os.path.exists(
    os.path.join(os.path.dirname(plist_path), "LaunchScreen.storyboardc")
):
    info.pop("UILaunchStoryboardName", None)
info.setdefault(
    "UISupportedInterfaceOrientations",
    [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
    ],
)
info.setdefault(
    "UISupportedInterfaceOrientations~ipad",
    [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationPortraitUpsideDown",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
    ],
)
info.setdefault("ITSAppUsesNonExemptEncryption", False)
# Remove macOS .icns reference if carried over from bundle metadata.
if str(info.get("CFBundleIconFile", "")).endswith(".icns"):
    info.pop("CFBundleIconFile", None)

if os.path.isfile(icon_partial_path):
    with open(icon_partial_path, "rb") as pf:
        icon_info = plistlib.load(pf)
    for k, v in icon_info.items():
        info[k] = v

if "UIApplicationSceneManifest" not in info:
    info["UIApplicationSceneManifest"] = {
        "UIApplicationSupportsMultipleScenes": False,
        "UISceneConfigurations": {
            "UIWindowSceneSessionRoleApplication": [
                {
                    "UISceneConfigurationName": "Default Configuration",
                    "UISceneDelegateClassName": "DshSceneDelegate",
                }
            ]
        },
    }

# Register `dsh://` custom URL scheme for zero-typing one-time mobile pairing (`dsh://pair?...`).
url_types = list(info.get("CFBundleURLTypes") or [])
has_dsh_scheme = any(
    isinstance(entry, dict) and "dsh" in [str(s).lower() for s in (entry.get("CFBundleURLSchemes") or [])]
    for entry in url_types
)
if not has_dsh_scheme:
    url_types.append(
        {
            "CFBundleTypeRole": "Editor",
            "CFBundleURLName": f"{bundle_id}.pair",
            "CFBundleURLSchemes": ["dsh"],
        }
    )
    info["CFBundleURLTypes"] = url_types

with open(plist_path, "wb") as f:
    plistlib.dump(info, f, fmt=plistlib.FMT_XML)
PYEOF

if [[ -n "${RESOLVED_SIGN_HASH}" && -n "${RESOLVED_PROFILE_PATH}" && -f "${RESOLVED_PROFILE_PATH}" ]]; then
  echo "[run-ios-device] embedding provisioning profile and expanding entitlements for '${BUNDLE_ID}'..."
  cp "${RESOLVED_PROFILE_PATH}" "${OUT_APP}/embedded.mobileprovision"
  ENTITLEMENTS_PLIST="${WORK_DIR}/entitlements.plist"
  python3 - "${RESOLVED_PROFILE_PATH}" "${BUNDLE_ID}" "${ENTITLEMENTS_PLIST}" <<'PYEOF'
import plistlib, subprocess, sys

profile_path, bundle_id, out_path = sys.argv[1:4]
xml_bytes = subprocess.check_output(["security", "cms", "-D", "-i", profile_path], stderr=subprocess.DEVNULL)
profile = plistlib.loads(xml_bytes)
ent = dict(profile.get("Entitlements") or {})

team_id = str(ent.get("com.apple.developer.team-identifier") or "")
if not team_id:
    team_ids = profile.get("TeamIdentifier") or []
    if team_ids:
        team_id = str(team_ids[0])
if not team_id:
    raw_app_id = str(ent.get("application-identifier") or "")
    if "." in raw_app_id:
        team_id = raw_app_id.split(".", 1)[0]

concrete_app_id = f"{team_id}.{bundle_id}" if team_id else bundle_id

def expand_wildcard(val):
    s = str(val)
    if s.endswith(".*") and team_id and s.startswith(f"{team_id}."):
        prefix = s[len(team_id) + 1 : -1]
        if prefix == "" or bundle_id.startswith(prefix):
            return concrete_app_id
    return s

if "application-identifier" in ent:
    ent["application-identifier"] = expand_wildcard(ent["application-identifier"])
else:
    ent["application-identifier"] = concrete_app_id

if team_id:
    ent["com.apple.developer.team-identifier"] = team_id

if isinstance(ent.get("keychain-access-groups"), list):
    ent["keychain-access-groups"] = [expand_wildcard(g) for g in ent["keychain-access-groups"]]

with open(out_path, "wb") as f:
    plistlib.dump(ent, f, fmt=plistlib.FMT_XML)
PYEOF

  echo "[run-ios-device] signing with '${RESOLVED_SIGN_NAME}' (${RESOLVED_SIGN_HASH})..."
  codesign --force --deep --sign "${RESOLVED_SIGN_HASH}" --entitlements "${ENTITLEMENTS_PLIST}" "${OUT_APP}"
  codesign --verify --deep --strict "${OUT_APP}"
  echo "[run-ios-device] signature verified."
elif [[ "${BUILD_ONLY}" -eq 1 ]]; then
  echo "[run-ios-device] built unsigned arm64 device bundle (--build-only)."
  print_signing_guide
  exit 0
else
  echo "[run-ios-device] ERROR: matching Apple Development certificate and .mobileprovision are required to install onto a physical iPhone." >&2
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

echo "[run-ios-device] installing ${BUNDLE_ID} onto ${SELECTED_NAME} (${SELECTED_UDID})..."
xcrun devicectl device install app --device "${SELECTED_UDID}" "${OUT_APP}"

if [[ "${LAUNCH_AFTER}" -eq 1 ]]; then
  echo "[run-ios-device] launching ${BUNDLE_ID} on ${SELECTED_NAME}..."
  xcrun devicectl device process launch --device "${SELECTED_UDID}" "${BUNDLE_ID}"
fi
