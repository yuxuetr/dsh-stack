#!/usr/bin/env bash
set -euo pipefail

# Manage per-device revocable tokens (`auth-tokens.json`) and redacted audit logs
# (`auth-audit.jsonl`) on remote `/data/dsh-server/data` (or locally via --local).
#
# Plaintext tokens are NEVER stored on disk (only SHA-256 digests). Revoking a
# device token takes effect immediately on the next request without restarting
# dsh-server and simultaneously invalidates that device's Web session cookie.

REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
TOKENS_FILE="${DSH_TOKENS_FILE:-${REMOTE_DIR}/data/auth-tokens.json}"
AUDIT_FILE="${DSH_AUTH_AUDIT_LOG:-${REMOTE_DIR}/data/auth-audit.jsonl}"

usage() {
  cat <<'EOF'
Usage: manage-tokens.sh [--local] <command> [args]

Commands:
  list                              List configured device tokens (never shows hashes or secrets)
  add <label> [--id <id>] [--raw]   Generate a new device token (printed once) and store SHA-256 only
  revoke <id>                       Immediately revoke one device token + its Web Cookie session
  delete <id>                       Permanently remove a token record from auth-tokens.json
  audit [--tail <N>]                Show the latest N redacted JSONL auth audit entries (default: 30)

Options:
  --local                           Operate on local DSH_TOKENS_FILE / DSH_AUTH_AUDIT_LOG instead of SSH
  -h, --help                        Show this help message
EOF
}

if [[ $# -eq 0 ]]; then
  usage
  exit 2
fi

while [[ $# -gt 0 ]]; do
  case "$1" in
    --local)
      REMOTE_HOST="__LOCAL__"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      break
      ;;
  esac
done

CMD="${1:-}"
shift || true

run_target() {
  if [[ "${REMOTE_HOST}" == "__LOCAL__" ]]; then
    python3 - "$@"
  else
    ssh "${REMOTE_HOST}" "python3 - $(printf '%q ' "$@")"
  fi
}

case "${CMD}" in
  list)
    run_target "${TOKENS_FILE}" <<'PY_LIST'
import json, os, sys

path = sys.argv[1]
print("ID                   STATUS    LABEL                          CREATED                   REVOKED")
print("primary              active    DSH_API_TOKEN (.env)           built-in                  -")
if not os.path.exists(path):
  sys.exit(0)
with open(path, "r", encoding="utf-8") as fh:
  doc = json.load(fh)
tokens = doc.get("tokens", []) if isinstance(doc, dict) else (doc if isinstance(doc, list) else [])
for item in tokens:
  tid = str(item.get("id", ""))[:20]
  label = str(item.get("label", ""))[:30]
  created = str(item.get("createdAt", "-"))[:25]
  revoked_at = item.get("revokedAt")
  status = "revoked" if revoked_at else "active"
  rev_disp = str(revoked_at)[:25] if revoked_at else "-"
  print(f"{tid:<20} {status:<9} {label:<30} {created:<25} {rev_disp}")
PY_LIST
    ;;

  add)
    LABEL="${1:-}"
    if [[ -z "${LABEL}" || "${LABEL}" == --* ]]; then
      echo "[manage-tokens] ERROR: add requires a device <label>" >&2
      exit 2
    fi
    shift
    CUSTOM_ID=""
    RAW_ONLY="0"
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --id)
          [[ $# -ge 2 ]] || { echo "[manage-tokens] ERROR: --id requires a value" >&2; exit 2; }
          CUSTOM_ID="$2"
          shift 2
          ;;
        --raw|--raw-token-only)
          RAW_ONLY="1"
          shift
          ;;
        *)
          echo "[manage-tokens] ERROR: unknown option for add: $1" >&2
          exit 2
          ;;
      esac
    done
    run_target "${TOKENS_FILE}" "${LABEL}" "${CUSTOM_ID}" "${RAW_ONLY}" <<'PY_ADD'
import datetime, hashlib, json, os, re, secrets, sys, tempfile

path, label, custom_id, raw_only = sys.argv[1:5]
id_re = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")

parent = os.path.dirname(path)
if parent:
  os.makedirs(parent, mode=0o700, exist_ok=True)

doc = {"version": 1, "tokens": []}
if os.path.exists(path):
  with open(path, "r", encoding="utf-8") as fh:
    loaded = json.load(fh)
    if isinstance(loaded, dict) and isinstance(loaded.get("tokens"), list):
      doc = loaded

existing_ids = {"primary"} | {str(t.get("id", "")) for t in doc["tokens"]}
token_id = custom_id.strip() if custom_id.strip() else f"dev-{secrets.token_hex(4)}"
if not id_re.match(token_id):
  raise SystemExit(f"[manage-tokens] ERROR: invalid token id: {token_id}")
if token_id in existing_ids:
  raise SystemExit(f"[manage-tokens] ERROR: token id already exists: {token_id}")

raw_token = f"dsh_{secrets.token_hex(32)}"
digest_hex = hashlib.sha256(raw_token.encode("utf-8")).hexdigest()
created_at = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

doc["tokens"].append({
  "id": token_id,
  "label": label.strip()[:80],
  "sha256": digest_hex,
  "createdAt": created_at,
  "revokedAt": None,
})

fd, tmp_path = tempfile.mkstemp(prefix=".auth-tokens.", dir=parent or ".")
try:
  os.fchmod(fd, 0o600)
  with os.fdopen(fd, "w", encoding="utf-8") as fh:
    json.dump(doc, fh, indent=2)
    fh.write("\n")
    fh.flush()
    os.fsync(fh.fileno())
  os.replace(tmp_path, path)
  os.chmod(path, 0o600)
except Exception:
  if os.path.exists(tmp_path):
    os.unlink(tmp_path)
  raise

if raw_only == "1":
  print(f"{token_id}\t{raw_token}")
else:
  print(f"[manage-tokens] created device token id={token_id} label={label.strip()} (SHA-256 stored in {path})")
  print(f"[manage-tokens] save this token now — it cannot be recovered again:")
  print(raw_token)
PY_ADD
    ;;

  revoke)
    TARGET_ID="${1:-}"
    if [[ -z "${TARGET_ID}" ]]; then
      echo "[manage-tokens] ERROR: revoke requires a token <id>" >&2
      exit 2
    fi
    if [[ "${TARGET_ID}" == "primary" ]]; then
      echo "[manage-tokens] ERROR: 'primary' comes from .env DSH_API_TOKEN; rotate it in .env instead" >&2
      exit 2
    fi
    run_target "${TOKENS_FILE}" "${TARGET_ID}" <<'PY_REVOKE'
import datetime, json, os, sys, tempfile

path, target_id = sys.argv[1:3]
if not os.path.exists(path):
  raise SystemExit(f"[manage-tokens] ERROR: token registry does not exist: {path}")
with open(path, "r", encoding="utf-8") as fh:
  doc = json.load(fh)
tokens = doc.get("tokens", []) if isinstance(doc, dict) else []
found = None
for item in tokens:
  if item.get("id") == target_id:
    found = item
    break
if found is None:
  raise SystemExit(f"[manage-tokens] ERROR: token id not found: {target_id}")
now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
found["revokedAt"] = now

parent = os.path.dirname(path) or "."
fd, tmp_path = tempfile.mkstemp(prefix=".auth-tokens.", dir=parent)
try:
  os.fchmod(fd, 0o600)
  with os.fdopen(fd, "w", encoding="utf-8") as fh:
    json.dump(doc, fh, indent=2)
    fh.write("\n")
    fh.flush()
    os.fsync(fh.fileno())
  os.replace(tmp_path, path)
  os.chmod(path, 0o600)
except Exception:
  if os.path.exists(tmp_path):
    os.unlink(tmp_path)
  raise
print(f"[manage-tokens] revoked token id={target_id} at {now} (active immediately, zero restart)")
PY_REVOKE
    ;;

  delete)
    TARGET_ID="${1:-}"
    if [[ -z "${TARGET_ID}" ]]; then
      echo "[manage-tokens] ERROR: delete requires a token <id>" >&2
      exit 2
    fi
    if [[ "${TARGET_ID}" == "primary" ]]; then
      echo "[manage-tokens] ERROR: cannot delete built-in 'primary' token" >&2
      exit 2
    fi
    run_target "${TOKENS_FILE}" "${TARGET_ID}" <<'PY_DELETE'
import json, os, sys, tempfile

path, target_id = sys.argv[1:3]
if not os.path.exists(path):
  raise SystemExit(f"[manage-tokens] ERROR: token registry does not exist: {path}")
with open(path, "r", encoding="utf-8") as fh:
  doc = json.load(fh)
tokens = doc.get("tokens", []) if isinstance(doc, dict) else []
new_tokens = [t for t in tokens if t.get("id") != target_id]
if len(new_tokens) == len(tokens):
  raise SystemExit(f"[manage-tokens] ERROR: token id not found: {target_id}")
doc["tokens"] = new_tokens

parent = os.path.dirname(path) or "."
fd, tmp_path = tempfile.mkstemp(prefix=".auth-tokens.", dir=parent)
try:
  os.fchmod(fd, 0o600)
  with os.fdopen(fd, "w", encoding="utf-8") as fh:
    json.dump(doc, fh, indent=2)
    fh.write("\n")
    fh.flush()
    os.fsync(fh.fileno())
  os.replace(tmp_path, path)
  os.chmod(path, 0o600)
except Exception:
  if os.path.exists(tmp_path):
    os.unlink(tmp_path)
  raise
print(f"[manage-tokens] deleted token id={target_id}")
PY_DELETE
    ;;

  audit)
    TAIL_N=30
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --tail)
          [[ $# -ge 2 ]] || { echo "[manage-tokens] ERROR: --tail requires a number" >&2; exit 2; }
          TAIL_N="$2"
          shift 2
          ;;
        *)
          echo "[manage-tokens] ERROR: unknown option for audit: $1" >&2
          exit 2
          ;;
      esac
    done
    if ! [[ "${TAIL_N}" =~ ^[0-9]+$ ]]; then
      echo "[manage-tokens] ERROR: --tail must be a non-negative integer" >&2
      exit 2
    fi
    if [[ "${REMOTE_HOST}" == "__LOCAL__" ]]; then
      if [[ -f "${AUDIT_FILE}" ]]; then
        tail -n "${TAIL_N}" "${AUDIT_FILE}"
      else
        echo "[manage-tokens] no audit log yet: ${AUDIT_FILE}"
      fi
    else
      ssh "${REMOTE_HOST}" "bash -s" -- "${AUDIT_FILE}" "${TAIL_N}" <<'REMOTE_AUDIT'
set -euo pipefail
AUDIT_FILE="$1"
TAIL_N="$2"
if [[ -f "${AUDIT_FILE}" ]]; then
  tail -n "${TAIL_N}" "${AUDIT_FILE}"
else
  echo "[manage-tokens] no audit log yet: ${AUDIT_FILE}"
fi
REMOTE_AUDIT
    fi
    ;;

  *)
    echo "[manage-tokens] ERROR: unknown command: ${CMD}" >&2
    usage >&2
    exit 2
    ;;
esac
