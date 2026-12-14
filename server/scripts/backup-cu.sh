#!/usr/bin/env bash
set -euo pipefail

# Online safe backup & integrity verification for remote `/data/dsh-server/data`.
# Uses SQLite Online Backup API (`sqlite3.Connection.backup`) so WAL-mode DBs
# (`session-query.sqlite`) are snapshotted consistently without stopping dsh-server,
# and strictly excludes `.env` so raw API keys / tokens are never archived.

REMOTE_HOST="${DSH_REMOTE_HOST:-dsh-server}"
REMOTE_DIR="${DSH_REMOTE_DIR:-/data/dsh-server}"
BACKUP_DIR="${DSH_BACKUP_DIR:-${REMOTE_DIR}/backups}"
RETAIN_DAYS=14
MODE="backup"
VERIFY_TARGET=""
PULL_DIR=""

usage() {
  cat <<'EOF'
Usage: backup-cu.sh [options]

Options:
  --retain-days <N>      Delete backup archives older than N days (default: 14)
  --backup-dir <path>    Remote backup directory (default: /data/dsh-server/backups)
  --list                 List existing backup archives on the remote host
  --verify <archive>     Verify SHA-256 and run SQLite PRAGMA integrity_check on an archive
  --pull <local-dir>     Download the newly created archive + .sha256 to a local directory (0600)
  --print-cron           Print a ready-to-use daily crontab entry and exit
  -h, --help             Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --retain-days)
      [[ $# -ge 2 ]] || { echo "[backup-cu] ERROR: --retain-days requires a number" >&2; exit 2; }
      RETAIN_DAYS="$2"
      shift 2
      ;;
    --backup-dir)
      [[ $# -ge 2 ]] || { echo "[backup-cu] ERROR: --backup-dir requires a path" >&2; exit 2; }
      BACKUP_DIR="$2"
      shift 2
      ;;
    --list)
      MODE="list"
      shift
      ;;
    --verify)
      [[ $# -ge 2 ]] || { echo "[backup-cu] ERROR: --verify requires an archive path or filename" >&2; exit 2; }
      MODE="verify"
      VERIFY_TARGET="$2"
      shift 2
      ;;
    --pull)
      [[ $# -ge 2 ]] || { echo "[backup-cu] ERROR: --pull requires a local directory" >&2; exit 2; }
      PULL_DIR="$2"
      shift 2
      ;;
    --print-cron)
      cat <<EOF
# Daily 03:30 online backup of DSH Server data (keeps 14 days, excludes .env)
30 3 * * * /usr/bin/env bash -lc 'DSH_REMOTE_DIR=${REMOTE_DIR} DSH_BACKUP_DIR=${BACKUP_DIR} ${REMOTE_DIR}/src/dsh-stack/server/scripts/backup-cu.sh --local --retain-days ${RETAIN_DAYS}' >> /var/log/dsh-backup.log 2>&1
EOF
      exit 0
      ;;
    --local)
      # Internal mode when executed directly on the server (e.g., from crontab)
      REMOTE_HOST="__LOCAL__"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "[backup-cu] ERROR: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if ! [[ "${RETAIN_DAYS}" =~ ^[0-9]+$ ]]; then
  echo "[backup-cu] ERROR: --retain-days must be a non-negative integer" >&2
  exit 2
fi

run_remote() {
  if [[ "${REMOTE_HOST}" == "__LOCAL__" ]]; then
    bash -s -- "$@"
  else
    ssh "${REMOTE_HOST}" "bash -s" -- "$@"
  fi
}

if [[ "${MODE}" == "list" ]]; then
  run_remote "${BACKUP_DIR}" <<'REMOTE_LIST'
set -euo pipefail
BACKUP_DIR="$1"
if [[ ! -d "${BACKUP_DIR}" ]]; then
  echo "[backup-cu] no backup directory yet: ${BACKUP_DIR}"
  exit 0
fi
ls -lh "${BACKUP_DIR}"/dsh-backup-*.tar.gz 2>/dev/null || echo "[backup-cu] no backup archives found in ${BACKUP_DIR}"
REMOTE_LIST
  exit 0
fi

if [[ "${MODE}" == "verify" ]]; then
  run_remote "${BACKUP_DIR}" "${VERIFY_TARGET}" <<'REMOTE_VERIFY'
set -euo pipefail
BACKUP_DIR="$1"
TARGET="$2"
if [[ "${TARGET}" != /* ]]; then
  TARGET="${BACKUP_DIR}/${TARGET}"
fi
if [[ ! -f "${TARGET}" ]]; then
  echo "[backup-cu] ERROR: archive not found: ${TARGET}" >&2
  exit 1
fi
if [[ -f "${TARGET}.sha256" ]]; then
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$(dirname "${TARGET}")" && sha256sum -c "$(basename "${TARGET}.sha256")")
  else
    (cd "$(dirname "${TARGET}")" && shasum -a 256 -c "$(basename "${TARGET}.sha256")")
  fi
else
  echo "[backup-cu] WARN: .sha256 sidecar missing for ${TARGET}"
fi
TMP_VERIFY="$(mktemp -d)"
chmod 700 "${TMP_VERIFY}"
trap 'rm -rf "${TMP_VERIFY}"' EXIT
tar -xzf "${TARGET}" -C "${TMP_VERIFY}"

python3 - "${TMP_VERIFY}" <<'PY_VERIFY'
import os, re, sys, sqlite3, json

root = sys.argv[1]
manifest_path = os.path.join(root, "manifest.json")
if os.path.isfile(manifest_path):
  with open(manifest_path, "r", encoding="utf-8") as fh:
    manifest = json.load(fh)
  print(f"[backup-cu] manifest: created={manifest.get('createdAt')} files={manifest.get('fileCount')} image={manifest.get('containerImage')}")

PRIVATE_KEY_HEADER_RE = re.compile(rb"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")
SSH_PRIV_NAME_RE = re.compile(r"^(id_.*|.*_(rsa|ed25519|ecdsa|dsa|key))$", re.IGNORECASE)

def is_forbidden_secret(rel_path, full_path):
  norm = rel_path.replace(os.sep, "/")
  base = os.path.basename(norm)
  if base == ".env" or base.startswith(".env."):
    return "env secret file"
  if base.endswith((".pem", ".key", ".p12", ".pfx")):
    return "private key/certificate extension"
  parts = norm.split("/")
  if "ssh" in parts and not base.endswith(".pub") and SSH_PRIV_NAME_RE.match(base):
    return "ssh private key filename"
  try:
    with open(full_path, "rb") as fh:
      head = fh.read(8192)
    if PRIVATE_KEY_HEADER_RE.search(head):
      return "private key PEM/OpenSSH header"
  except OSError:
    pass
  return None

for dirpath, _, filenames in os.walk(root):
  for name in filenames:
    full = os.path.join(dirpath, name)
    rel = os.path.relpath(full, root)
    reason = is_forbidden_secret(rel, full)
    if reason:
      raise SystemExit(f"[backup-cu] ERROR: archive unexpectedly contains secret ({reason}): {rel}")

sqlite_checked = 0
for dirpath, _, filenames in os.walk(root):
  for name in filenames:
    if name.endswith(".sqlite") or name.endswith(".db"):
      path = os.path.join(dirpath, name)
      conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
      try:
        rows = conn.execute("PRAGMA integrity_check").fetchall()
      finally:
        conn.close()
      if rows != [("ok",)]:
        raise SystemExit(f"[backup-cu] ERROR: SQLite integrity_check failed for {name}: {rows}")
      sqlite_checked += 1
      print(f"[backup-cu] SQLite PRAGMA integrity_check OK: {os.path.relpath(path, root)}")

print(f"[backup-cu] verification PASSED ({sqlite_checked} SQLite database(s) verified, 0 secrets archived)")
PY_VERIFY
REMOTE_VERIFY
  exit 0
fi

# Default mode: create online backup archive, verify SQLite integrity, rotate old backups.
ARCHIVE_NAME="$(run_remote "${REMOTE_DIR}" "${BACKUP_DIR}" "${RETAIN_DAYS}" <<'REMOTE_BACKUP'
set -euo pipefail
REMOTE_DIR="$1"
BACKUP_DIR="$2"
RETAIN_DAYS="$3"

mkdir -p "${BACKUP_DIR}"
chmod 700 "${BACKUP_DIR}"

STAMP="$(date -u +%Y%m%d-%H%M%S)"
ARCHIVE_NAME="dsh-backup-${STAMP}.tar.gz"
ARCHIVE_PATH="${BACKUP_DIR}/${ARCHIVE_NAME}"

STAGING="$(mktemp -d)"
chmod 700 "${STAGING}"
trap 'rm -rf "${STAGING}"' EXIT

mkdir -p "${STAGING}/data"

# 1. Copy non-SQLite runtime state (sessions, storages, profiles, attachments, auth-tokens.json,
#    gitconfig, ssh/config, ssh/known_hosts).
#    Strictly excludes live SQLite/WAL/SHM files (handled via Online Backup API below), .env,
#    and SSH/TLS private keys.
if [[ -d "${REMOTE_DIR}/data" ]]; then
  tar -C "${REMOTE_DIR}/data" \
    --exclude='*.sqlite' \
    --exclude='*.sqlite-wal' \
    --exclude='*.sqlite-shm' \
    --exclude='*.db' \
    --exclude='*.db-wal' \
    --exclude='*.db-shm' \
    --exclude='*.lock' \
    --exclude='.env' \
    --exclude='.env.*' \
    --exclude='*.pem' \
    --exclude='*.key' \
    --exclude='*.p12' \
    --exclude='*.pfx' \
    --exclude='ssh/id_*' \
    --exclude='ssh/*_key' \
    --exclude='ssh/*_rsa' \
    --exclude='ssh/*_ed25519' \
    --exclude='ssh/*_ecdsa' \
    --exclude='ssh/*_dsa' \
    -cf - . | tar -C "${STAGING}/data" -xf -
fi

if [[ -f "${REMOTE_DIR}/docker-compose.yml" ]]; then
  cp "${REMOTE_DIR}/docker-compose.yml" "${STAGING}/docker-compose.yml"
fi

CONTAINER_IMAGE="$(docker inspect --format '{{.Config.Image}} ({{.Image}})' dsh-server 2>/dev/null || echo 'not-running')"

# 2. Scrub any remaining private keys by content/filename & online-backup all SQLite DBs
python3 - "${REMOTE_DIR}/data" "${STAGING}" "${STAMP}" "${CONTAINER_IMAGE}" <<'PY_BACKUP'
import json, os, re, sqlite3, sys

src_root, staging_root, stamp, container_image = sys.argv[1:5]
dst_data_root = os.path.join(staging_root, "data")
verified_dbs = []
scrubbed_secrets = []

PRIVATE_KEY_HEADER_RE = re.compile(rb"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")
SSH_PRIV_NAME_RE = re.compile(r"^(id_.*|.*_(rsa|ed25519|ecdsa|dsa|key))$", re.IGNORECASE)

def is_forbidden_secret(rel_path, full_path):
  norm = rel_path.replace(os.sep, "/")
  base = os.path.basename(norm)
  if base == ".env" or base.startswith(".env."):
    return True
  if base.endswith((".pem", ".key", ".p12", ".pfx")):
    return True
  parts = norm.split("/")
  if "ssh" in parts and not base.endswith(".pub") and SSH_PRIV_NAME_RE.match(base):
    return True
  try:
    with open(full_path, "rb") as fh:
      head = fh.read(8192)
    if PRIVATE_KEY_HEADER_RE.search(head):
      return True
  except OSError:
    pass
  return False

if os.path.isdir(dst_data_root):
  for dirpath, _, filenames in os.walk(dst_data_root):
    for name in filenames:
      full_path = os.path.join(dirpath, name)
      rel_path = os.path.relpath(full_path, dst_data_root)
      if is_forbidden_secret(rel_path, full_path):
        os.unlink(full_path)
        scrubbed_secrets.append(rel_path.replace(os.sep, "/"))
        print(f"[backup-cu] excluded private key/secret from archive: {rel_path}", file=sys.stderr)

if os.path.isdir(src_root):
  for dirpath, _, filenames in os.walk(src_root):
    for name in filenames:
      if not (name.endswith(".sqlite") or name.endswith(".db")):
        continue
      src_path = os.path.join(dirpath, name)
      rel_path = os.path.relpath(src_path, src_root)
      dst_path = os.path.join(dst_data_root, rel_path)
      os.makedirs(os.path.dirname(dst_path), exist_ok=True)
      src_conn = sqlite3.connect(src_path, timeout=30.0)
      dst_conn = sqlite3.connect(dst_path)
      try:
        src_conn.backup(dst_conn)
        dst_conn.commit()
        rows = dst_conn.execute("PRAGMA integrity_check").fetchall()
      finally:
        dst_conn.close()
        src_conn.close()
      if rows != [("ok",)]:
        raise SystemExit(f"[backup-cu] ERROR: PRAGMA integrity_check failed for {rel_path}: {rows}")
      os.chmod(dst_path, 0o600)
      verified_dbs.append(rel_path)
      print(f"[backup-cu] online SQLite backup + integrity_check OK: {rel_path}", file=sys.stderr)

file_count = sum(len(files) for _, _, files in os.walk(staging_root))
manifest = {
  "createdAt": stamp,
  "containerImage": container_image,
  "sqliteVerified": verified_dbs,
  "fileCount": file_count,
  "excludedSecrets": [".env", ".env.*", "ssh/id_*", "*.pem", "*.key", "*.p12", "*.pfx"],
  "scrubbedRuntimeSecrets": sorted(scrubbed_secrets),
}
with open(os.path.join(staging_root, "manifest.json"), "w", encoding="utf-8") as fh:
  json.dump(manifest, fh, indent=2)
  fh.write("\n")
PY_BACKUP

# 3. Create compressed tarball with 0600 permissions + SHA-256 sidecar
umask 077
tar -C "${STAGING}" -czf "${ARCHIVE_PATH}" .
chmod 600 "${ARCHIVE_PATH}"
if command -v sha256sum >/dev/null 2>&1; then
  (cd "${BACKUP_DIR}" && sha256sum "${ARCHIVE_NAME}" > "${ARCHIVE_NAME}.sha256")
else
  (cd "${BACKUP_DIR}" && shasum -a 256 "${ARCHIVE_NAME}" > "${ARCHIVE_NAME}.sha256")
fi
chmod 600 "${ARCHIVE_PATH}.sha256"

# 4. Prune old archives beyond retention window
PRUNED=0
if [[ "${RETAIN_DAYS}" -gt 0 ]]; then
  while IFS= read -r old_file; do
    [[ -n "${old_file}" ]] || continue
    rm -f "${old_file}" "${old_file}.sha256"
    PRUNED=$((PRUNED + 1))
  done < <(find "${BACKUP_DIR}" -maxdepth 1 -type f -name 'dsh-backup-*.tar.gz' -mtime "+${RETAIN_DAYS}")
fi

SIZE_H="$(du -h "${ARCHIVE_PATH}" | awk '{print $1}')"
echo "[backup-cu] created ${ARCHIVE_PATH} (${SIZE_H}, retain=${RETAIN_DAYS}d, pruned=${PRUNED})" >&2
echo "${ARCHIVE_NAME}"
REMOTE_BACKUP
)"

echo "[backup-cu] remote archive ready: ${BACKUP_DIR}/${ARCHIVE_NAME}"

if [[ -n "${PULL_DIR}" && "${REMOTE_HOST}" != "__LOCAL__" ]]; then
  mkdir -p "${PULL_DIR}"
  chmod 700 "${PULL_DIR}"
  scp -q "${REMOTE_HOST}:${BACKUP_DIR}/${ARCHIVE_NAME}" "${PULL_DIR}/${ARCHIVE_NAME}"
  scp -q "${REMOTE_HOST}:${BACKUP_DIR}/${ARCHIVE_NAME}.sha256" "${PULL_DIR}/${ARCHIVE_NAME}.sha256"
  chmod 600 "${PULL_DIR}/${ARCHIVE_NAME}" "${PULL_DIR}/${ARCHIVE_NAME}.sha256"
  echo "[backup-cu] downloaded local copy to ${PULL_DIR}/${ARCHIVE_NAME}"
fi
