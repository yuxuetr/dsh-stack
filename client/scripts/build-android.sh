#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${CLIENT_ROOT}/apps/dsh-app"
DIST_DIR="${CLIENT_ROOT}/dist/android"
MODE="release"
CHECK_ONLY=0
INSTALL_APK=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --debug) MODE="debug"; shift ;;
    --release) MODE="release"; shift ;;
    --check-only) CHECK_ONLY=1; shift ;;
    --install) INSTALL_APK=1; shift ;;
    *)
      echo "Usage: $0 [--release | --debug] [--check-only] [--install]" >&2
      exit 2
      ;;
  esac
done

# Auto-discover Android SDK & NDK from standard macOS / Linux locations when env vars are unset.
if [[ -z "${ANDROID_HOME:-}" ]]; then
  for candidate in "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
    if [[ -d "$candidate" ]]; then
      export ANDROID_HOME="$candidate"
      break
    fi
  done
fi

if [[ -z "${ANDROID_NDK_HOME:-}" && -n "${ANDROID_HOME:-}" && -d "${ANDROID_HOME}/ndk" ]]; then
  LATEST_NDK="$(ls -1 "${ANDROID_HOME}/ndk" 2>/dev/null | sort -V | tail -n 1 || true)"
  if [[ -n "${LATEST_NDK}" ]]; then
    export ANDROID_NDK_HOME="${ANDROID_HOME}/ndk/${LATEST_NDK}"
  fi
fi
export NDK_HOME="${NDK_HOME:-${ANDROID_NDK_HOME:-}}"

# Auto-discover JDK 17+ from local Android JDK, Android Studio JBR, Homebrew, or macOS java_home
# (also recovers automatically when an inherited JAVA_HOME points to a removed JDK path).
if [[ -z "${JAVA_HOME:-}" || ! -x "${JAVA_HOME}/bin/java" ]]; then
  JAVA_HOME=""
  for candidate in \
    "$HOME"/Library/Android/jdk/*/Contents/Home \
    "/Applications/Android Studio.app/Contents/jbr/Contents/Home" \
    "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home" \
    "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home"; do
    if [[ -x "${candidate}/bin/java" ]]; then
      export JAVA_HOME="${candidate}"
      break
    fi
  done
fi
if [[ -z "${JAVA_HOME:-}" || ! -x "${JAVA_HOME}/bin/java" ]] && command -v /usr/libexec/java_home >/dev/null 2>&1; then
  export JAVA_HOME="$(/usr/libexec/java_home 2>/dev/null || true)"
fi
if [[ -n "${JAVA_HOME:-}" && -d "${JAVA_HOME}/bin" ]]; then
  export PATH="${JAVA_HOME}/bin:${PATH}"
fi
if [[ -n "${ANDROID_HOME:-}" && -d "${ANDROID_HOME}/platform-tools" ]]; then
  export PATH="${ANDROID_HOME}/platform-tools:${PATH}"
fi

MISSING=0
echo "[build-android] toolchain check:"
echo "  ANDROID_HOME     = ${ANDROID_HOME:-<missing>}"
echo "  ANDROID_NDK_HOME = ${ANDROID_NDK_HOME:-<missing>}"
echo "  JAVA_HOME        = ${JAVA_HOME:-<missing>}"

if [[ -z "${JAVA_HOME:-}" || ! -x "${JAVA_HOME}/bin/java" ]]; then
  echo "[build-android] ERROR: JDK 17+ not found (set JAVA_HOME or install Temurin JDK 17 under ~/Library/Android/jdk)." >&2
  MISSING=1
fi

if [[ -z "${ANDROID_HOME:-}" || ! -d "${ANDROID_HOME}" ]]; then
  echo "[build-android] ERROR: Android SDK not found (install Android Studio / command-line tools and set ANDROID_HOME)." >&2
  MISSING=1
fi
if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "${ANDROID_NDK_HOME}" ]]; then
  echo "[build-android] ERROR: Android NDK not found under \${ANDROID_HOME}/ndk." >&2
  echo "  Install via Android Studio SDK Manager -> SDK Tools -> NDK (Side by side), or:" >&2
  echo "  sdkmanager \"ndk;27.2.12479018\" \"platforms;android-35\" \"build-tools;35.0.0\"" >&2
  MISSING=1
fi
if ! rustup target list --installed | grep -qx "aarch64-linux-android"; then
  echo "[build-android] ERROR: missing Rust target aarch64-linux-android (run: rustup target add aarch64-linux-android)." >&2
  MISSING=1
fi
if ! command -v dx >/dev/null 2>&1; then
  echo "[build-android] ERROR: dioxus-cli (dx) not found in PATH." >&2
  MISSING=1
fi

if [[ "${CHECK_ONLY}" -eq 1 ]]; then
  if [[ "${MISSING}" -eq 1 ]]; then
    echo "[build-android] check-only finished with missing prerequisites (see above)." >&2
    exit 1
  fi
  echo "[build-android] all Android prerequisites are present!"
  exit 0
fi

if [[ "${MISSING}" -eq 1 ]]; then
  exit 1
fi

# Forward active HTTP(S) proxy into Gradle JVM opts so first-run Android plugin fetches succeed.
PROXY_RAW="${HTTPS_PROXY:-${https_proxy:-${HTTP_PROXY:-${http_proxy:-}}}}"
if [[ -z "${PROXY_RAW}" ]] && command -v scutil >/dev/null 2>&1; then
  PROXY_RAW="$(scutil --proxy 2>/dev/null | awk '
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
if [[ -n "${PROXY_RAW}" ]]; then
  PROXY_HOST_PORT="${PROXY_RAW#http://}"
  PROXY_HOST_PORT="${PROXY_HOST_PORT#https://}"
  PROXY_HOST_PORT="${PROXY_HOST_PORT%%/*}"
  PROXY_HOST="${PROXY_HOST_PORT%%:*}"
  PROXY_PORT="${PROXY_HOST_PORT##*:}"
  if [[ -n "${PROXY_HOST}" && -n "${PROXY_PORT}" && "${PROXY_HOST}" != "${PROXY_PORT}" ]]; then
    export GRADLE_OPTS="${GRADLE_OPTS:-} -Dhttp.proxyHost=${PROXY_HOST} -Dhttp.proxyPort=${PROXY_PORT} -Dhttps.proxyHost=${PROXY_HOST} -Dhttps.proxyPort=${PROXY_PORT}"
  fi
fi

echo "[build-android] compiling Tailwind CSS..."
node "${CLIENT_ROOT}/scripts/build-css.mjs"

OUT_STAGE="$(mktemp -d "/tmp/dsh-android-bundle.XXXXXX")"
trap 'rm -rf "${OUT_STAGE}"' EXIT

BUILD_FLAGS=(--android --no-default-features --features mobile --offline --package-types apk --out-dir "${OUT_STAGE}")
if [[ "${MODE}" == "release" ]]; then
  BUILD_FLAGS+=(--release)
fi

echo "[build-android] building Android APK via dx bundle (${MODE})..."
(cd "${APP_DIR}" && dx bundle "${BUILD_FLAGS[@]}")

APK_PATH="$(find "${OUT_STAGE}" -type f -name '*.apk' 2>/dev/null | head -n 1 || true)"
if [[ -z "${APK_PATH}" || ! -f "${APK_PATH}" ]]; then
  CARGO_TARGET_DIR_RESOLVED="${CARGO_TARGET_DIR:-$(cargo metadata --manifest-path "${CLIENT_ROOT}/Cargo.toml" --no-deps --format-version 1 | node -e 'const fs=require("fs"); console.log(JSON.parse(fs.readFileSync(0,"utf8")).target_directory)')}"
  APK_PATH="$(find "${CARGO_TARGET_DIR_RESOLVED}/dx" -path "*/dsh-app/${MODE}/android/*" -type f -name '*.apk' 2>/dev/null | head -n 1 || true)"
fi
if [[ -z "${APK_PATH}" || ! -f "${APK_PATH}" ]]; then
  echo "[build-android] ERROR: built .apk not found in ${OUT_STAGE} or dx target directory" >&2
  exit 1
fi

mkdir -p "${DIST_DIR}"
OUT_APK="${DIST_DIR}/DSH-Desktop-${MODE}-arm64.apk"
cp "${APK_PATH}" "${OUT_APK}"
echo "[build-android] APK ready: ${OUT_APK}"
ls -lh "${OUT_APK}"

if [[ "${INSTALL_APK}" -eq 1 ]]; then
  if ! command -v adb >/dev/null 2>&1; then
    echo "[build-android] ERROR: adb not found in PATH." >&2
    exit 1
  fi
  echo "[build-android] installing APK to connected Android device via adb..."
  adb install -r "${OUT_APK}"
fi
