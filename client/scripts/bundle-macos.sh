#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${CLIENT_ROOT}/apps/dsh-app"
DIST_DIR="${CLIENT_ROOT}/dist/macos"
INSTALL_APP=0
SKIP_DMG=0
OPEN_APP=0
SIGN_IDENTITY="${DSH_MACOS_SIGN_IDENTITY:-}"
LOCAL_CERT_NAME="${DSH_LOCAL_CERT_NAME:-DSH Desktop Local Dev}"
FORCE_ADHOC=0
NOTARIZE=0
NOTARY_PROFILE="${DSH_MACOS_NOTARY_PROFILE:-}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install) INSTALL_APP=1; shift ;;
    --skip-dmg) SKIP_DMG=1; shift ;;
    --open) OPEN_APP=1; shift ;;
    --ad-hoc) FORCE_ADHOC=1; shift ;;
    --local-cert)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --local-cert requires a keychain certificate common name" >&2
        exit 2
      fi
      LOCAL_CERT_NAME="$2"
      shift 2
      ;;
    --sign-identity)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --sign-identity requires a signing identity string" >&2
        exit 2
      fi
      SIGN_IDENTITY="$2"
      shift 2
      ;;
    --notarize) NOTARIZE=1; shift ;;
    --notary-profile)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --notary-profile requires a notarytool keychain profile name" >&2
        exit 2
      fi
      NOTARY_PROFILE="$2"
      shift 2
      ;;
    *)
      echo "Usage: $0 [--install] [--skip-dmg] [--open] [--ad-hoc] [--local-cert <cn>] [--sign-identity <id>] [--notarize --notary-profile <profile>]" >&2
      exit 2
      ;;
  esac
done

if [[ "${NOTARIZE}" -eq 1 ]]; then
  if [[ -z "${SIGN_IDENTITY}" ]]; then
    echo "[bundle-macos] ERROR: --notarize requires --sign-identity (Developer ID Application)" >&2
    exit 2
  fi
  if [[ -z "${NOTARY_PROFILE}" ]]; then
    echo "[bundle-macos] ERROR: --notarize requires --notary-profile <keychain-profile> (or DSH_MACOS_NOTARY_PROFILE)" >&2
    exit 2
  fi
  if [[ "${SKIP_DMG}" -eq 1 ]]; then
    echo "[bundle-macos] ERROR: --notarize requires DMG packaging (cannot combine with --skip-dmg)" >&2
    exit 2
  fi
fi

if [[ ! -f "${APP_DIR}/assets/icons/app-icon.icns" ]]; then
  echo "[bundle-macos] generating missing icon assets..."
  bash "${CLIENT_ROOT}/scripts/generate-icons.sh"
fi

echo "[bundle-macos] compiling Tailwind CSS..."
node "${CLIENT_ROOT}/scripts/build-css.mjs"

OUT_STAGE="$(mktemp -d "/tmp/dsh-macos-bundle.XXXXXX")"
trap 'rm -rf "${OUT_STAGE}"' EXIT

echo "[bundle-macos] building macOS Release .app bundle via dx bundle..."
(
  cd "${APP_DIR}"
  dx bundle \
    --macos \
    --release \
    --no-default-features \
    --features desktop \
    --package-types macos \
    --out-dir "${OUT_STAGE}" \
    --offline
)

BUILT_APP="$(find "${OUT_STAGE}" -maxdepth 4 -type d -name '*.app' | head -n 1)"
if [[ -z "${BUILT_APP}" || ! -d "${BUILT_APP}" ]]; then
  echo "[bundle-macos] ERROR: no .app bundle found under ${OUT_STAGE}" >&2
  find "${OUT_STAGE}" -maxdepth 4 >&2 || true
  exit 1
fi
echo "[bundle-macos] built bundle: ${BUILT_APP}"

mkdir -p "${DIST_DIR}"
TARGET_APP="${DIST_DIR}/DSH Desktop.app"
rm -rf "${TARGET_APP}"
ditto "${BUILT_APP}" "${TARGET_APP}"

# Ensure Info.plist carries our clean display name and icon file, then apply a valid ad-hoc signature.
PLIST="${TARGET_APP}/Contents/Info.plist"
if [[ -f "${PLIST}" ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleDisplayName DSH Desktop" "${PLIST}" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Add :CFBundleDisplayName string DSH Desktop" "${PLIST}"
fi

SIGN_MODE="adhoc"
RESOLVED_SIGN_ID="-"
if [[ -n "${SIGN_IDENTITY}" ]]; then
  RESOLVED_SIGN_ID="${SIGN_IDENTITY}"
  if [[ "${NOTARIZE}" -eq 1 || "${SIGN_IDENTITY}" == Developer\ ID\ Application:* ]]; then
    SIGN_MODE="developer-id"
  else
    SIGN_MODE="local-cert"
  fi
elif [[ "${FORCE_ADHOC}" -eq 0 && -n "${LOCAL_CERT_NAME}" ]]; then
  if security find-identity -v -p codesigning 2>/dev/null | grep -Fq "\"${LOCAL_CERT_NAME}\""; then
    RESOLVED_SIGN_ID="${LOCAL_CERT_NAME}"
    SIGN_MODE="local-cert"
  fi
fi

if [[ "${SIGN_MODE}" == "developer-id" ]]; then
  echo "[bundle-macos] signing with Developer ID (Hardened Runtime + timestamp)..."
  codesign --force --deep --options runtime --timestamp --sign "${RESOLVED_SIGN_ID}" "${TARGET_APP}"
elif [[ "${SIGN_MODE}" == "local-cert" ]]; then
  echo "[bundle-macos] signing with local fixed certificate (${RESOLVED_SIGN_ID})..."
  codesign --force --deep --sign "${RESOLVED_SIGN_ID}" "${TARGET_APP}"
else
  echo "[bundle-macos] signing ad-hoc for local Apple Silicon / macOS launch..."
  codesign --force --deep --sign - "${TARGET_APP}"
fi
codesign --verify --deep --strict "${TARGET_APP}"

echo "[bundle-macos] app ready: ${TARGET_APP}"
ls -lh "${TARGET_APP}/Contents/MacOS" "${TARGET_APP}/Contents/Resources"

if [[ "${SKIP_DMG}" -eq 0 ]]; then
  APP_VER="$(awk -F'"' '/^version =/{print $2; exit}' "${CLIENT_ROOT}/Cargo.toml")"
  APP_VER="${APP_VER:-0.1.0}"
  ARCH="$(uname -m)"
  DMG_STAGE="${OUT_STAGE}/dmg-root"
  DMG_OUT="${DIST_DIR}/DSH-Desktop-${APP_VER}-${ARCH}.dmg"
  mkdir -p "${DMG_STAGE}"
  ditto "${TARGET_APP}" "${DMG_STAGE}/DSH Desktop.app"
  ln -s /Applications "${DMG_STAGE}/Applications"
  rm -f "${DMG_OUT}"
  echo "[bundle-macos] creating compressed DMG: ${DMG_OUT}..."
  hdiutil create \
    -volname "DSH Desktop" \
    -srcfolder "${DMG_STAGE}" \
    -ov \
    -format UDZO \
    "${DMG_OUT}"
  echo "[bundle-macos] dmg ready: ${DMG_OUT}"
  ls -lh "${DMG_OUT}"

  if [[ "${SIGN_MODE}" == "developer-id" ]]; then
    echo "[bundle-macos] signing DMG with Developer ID..."
    codesign --force --timestamp --sign "${RESOLVED_SIGN_ID}" "${DMG_OUT}"
    codesign --verify --strict "${DMG_OUT}"
  fi

  if [[ "${NOTARIZE}" -eq 1 ]]; then
    echo "[bundle-macos] submitting DMG to Apple Notary service (profile=${NOTARY_PROFILE})..."
    xcrun notarytool submit "${DMG_OUT}" --keychain-profile "${NOTARY_PROFILE}" --wait
    echo "[bundle-macos] stapling notarization tickets..."
    xcrun stapler staple "${TARGET_APP}"
    xcrun stapler staple "${DMG_OUT}"
    spctl --assess --type execute --verbose "${TARGET_APP}" || true
  fi
fi

if [[ "${INSTALL_APP}" -eq 1 ]]; then
  echo "[bundle-macos] installing to /Applications/DSH Desktop.app..."
  rm -rf "/Applications/DSH Desktop.app"
  ditto "${TARGET_APP}" "/Applications/DSH Desktop.app"
  echo "[bundle-macos] installed: /Applications/DSH Desktop.app"
fi

if [[ "${OPEN_APP}" -eq 1 ]]; then
  if [[ "${INSTALL_APP}" -eq 1 ]]; then
    open "/Applications/DSH Desktop.app"
  else
    open "${TARGET_APP}"
  fi
fi
