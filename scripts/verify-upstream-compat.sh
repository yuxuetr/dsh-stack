#!/usr/bin/env bash
set -euo pipefail

# One-shot compatibility guard to run after pulling upstream deepseek-harness updates.
# Usage:
#   bash dsh-stack/scripts/verify-upstream-compat.sh          # full static + server + Rust checks
#   bash dsh-stack/scripts/verify-upstream-compat.sh --fast   # static + server unit tests only

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STACK_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
FAST_MODE=0

for arg in "$@"; do
  case "${arg}" in
    --fast) FAST_MODE=1 ;;
    -h|--help)
      echo "Usage: $0 [--fast]"
      echo "  --fast  Run static upstream contract checks and server unit tests only (skip Rust build/tests)."
      exit 0
      ;;
    *)
      echo "Unknown option: ${arg}" >&2
      exit 2
      ;;
  esac
done

echo "[verify-upstream-compat] 1/3 Static upstream package, patch, Dockerfile & isolation checks..."
node "${SCRIPT_DIR}/verify-upstream-compat.mjs"

echo "[verify-upstream-compat] 2/3 Server unit test suite..."
node --test "${STACK_ROOT}/server/tests/"*.test.mjs

if [[ "${FAST_MODE}" -eq 1 ]]; then
  echo "[verify-upstream-compat] --fast enabled: skipped Rust workspace tests & clippy."
  exit 0
fi

echo "[verify-upstream-compat] 3/3 Rust workspace unit tests & clippy (-D warnings)..."
cargo test --manifest-path "${STACK_ROOT}/client/Cargo.toml" --workspace --lib --bins --offline
cargo clippy --manifest-path "${STACK_ROOT}/client/Cargo.toml" --workspace --lib --bins --offline -- -D warnings

echo "[verify-upstream-compat] ALL CHECKS PASSED."
