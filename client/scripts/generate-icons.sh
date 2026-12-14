#!/usr/bin/env bash
set -euo pipefail

CLIENT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ICON_DIR="${CLIENT_ROOT}/apps/dsh-app/assets/icons"
SVG_SRC="${ICON_DIR}/dsh-desktop.svg"

if [[ ! -f "${SVG_SRC}" ]]; then
  echo "[generate-icons] ERROR: source SVG missing at ${SVG_SRC}" >&2
  exit 1
fi

for cmd in rsvg-convert iconutil magick; do
  if ! command -v "${cmd}" >/dev/null 2>&1; then
    echo "[generate-icons] ERROR: required tool '${cmd}' not found in PATH" >&2
    exit 1
  fi
done

WORK_DIR="$(mktemp -d "/tmp/dsh-icons.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

ICONSET_DIR="${WORK_DIR}/app-icon.iconset"
mkdir -p "${ICONSET_DIR}"

render_png() {
  local size="$1"
  local out="$2"
  rsvg-convert -w "${size}" -h "${size}" "${SVG_SRC}" -o "${out}"
}

echo "[generate-icons] rendering PNG sizes from ${SVG_SRC}..."
render_png 16 "${ICONSET_DIR}/icon_16x16.png"
render_png 32 "${ICONSET_DIR}/icon_16x16@2x.png"
render_png 32 "${ICONSET_DIR}/icon_32x32.png"
render_png 64 "${ICONSET_DIR}/icon_32x32@2x.png"
render_png 128 "${ICONSET_DIR}/icon_128x128.png"
render_png 256 "${ICONSET_DIR}/icon_128x128@2x.png"
render_png 256 "${ICONSET_DIR}/icon_256x256.png"
render_png 512 "${ICONSET_DIR}/icon_256x256@2x.png"
render_png 512 "${ICONSET_DIR}/icon_512x512.png"
render_png 1024 "${ICONSET_DIR}/icon_512x512@2x.png"

echo "[generate-icons] packing macOS app-icon.icns..."
iconutil -c icns "${ICONSET_DIR}" -o "${ICON_DIR}/app-icon.icns"

cp "${ICONSET_DIR}/icon_512x512@2x.png" "${ICON_DIR}/icon-1024.png"
cp "${ICONSET_DIR}/icon_512x512.png" "${ICON_DIR}/icon-512.png"
render_png 192 "${ICON_DIR}/icon-192.png"
render_png 180 "${ICON_DIR}/apple-touch-icon.png"
render_png 48 "${WORK_DIR}/icon_48.png"

echo "[generate-icons] packing multi-resolution favicon.ico..."
magick \
  "${ICONSET_DIR}/icon_16x16.png" \
  "${ICONSET_DIR}/icon_32x32.png" \
  "${WORK_DIR}/icon_48.png" \
  "${ICON_DIR}/favicon.ico"

ls -lh "${ICON_DIR}"
