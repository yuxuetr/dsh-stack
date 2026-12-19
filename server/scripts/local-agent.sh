#!/usr/bin/env bash
set -euo pipefail

# Manage a loopback-only (127.0.0.1) local DSH API Server instance so Desktop users
# can switch between a 24x7 remote server and a local AI Agent with direct access
# to local projects. Never binds to wildcard or LAN interfaces.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STACK_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"
REPO_ROOT="${DSH_REPO_ROOT:-$(cd "${STACK_DIR}/.." && pwd)}"

STATE_DIR="${DSH_LOCAL_AGENT_DIR:-${HOME}/.local/share/dsh-local-agent}"
DATA_DIR="${STATE_DIR}/data"
ENV_FILE="${STATE_DIR}/local.env"
PID_FILE="${STATE_DIR}/server.pid"
LOG_FILE="${STATE_DIR}/server.log"
SCRIPT_PATH_FILE="${STATE_DIR}/script-path"

PORT="${DSH_LOCAL_PORT:-23081}"
WORKSPACE_ROOT="${DSH_LOCAL_WORKSPACE_ROOT:-${HOME}}"
PROFILE="api-server"
BIND_HOST="127.0.0.1"

usage() {
  cat <<'EOF'
Usage: local-agent.sh <start|stop|status|token|logs> [options]

Commands:
  start   Start (or reuse) a loopback-only local DSH API Server on 127.0.0.1
  stop    Stop the running local DSH API Server process cleanly
  status  Print single-line JSON status (never prints plaintext tokens)
  token   Print the 0600 local DSH_API_TOKEN for client auto-configuration
  logs    Tail the last 80 lines of the local server log

Options:
  --port <port>          Loopback TCP port (default: 23081, env: DSH_LOCAL_PORT)
  --workspace <dir>      Default workspace root (default: $HOME)
  -h, --help             Show this help message
EOF
}

# Augment PATH so GUI-launched macOS apps locate Homebrew / nvm / local Node binaries.
export PATH="${PATH}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:${HOME}/.local/bin"

find_node_bin() {
  if [[ -n "${DSH_NODE_BIN:-}" && -x "${DSH_NODE_BIN}" ]]; then
    echo "${DSH_NODE_BIN}"
    return 0
  fi
  if command -v node >/dev/null 2>&1; then
    command -v node
    return 0
  fi
  for cand in /opt/homebrew/bin/node /usr/local/bin/node; do
    if [[ -x "${cand}" ]]; then
      echo "${cand}"
      return 0
    fi
  done
  return 1
}

ensure_state_dir() {
  mkdir -p "${STATE_DIR}" "${DATA_DIR}"
  chmod 700 "${STATE_DIR}" "${DATA_DIR}"
  printf '%s\n' "${SCRIPT_DIR}/local-agent.sh" > "${SCRIPT_PATH_FILE}"
  chmod 600 "${SCRIPT_PATH_FILE}"
}

read_env_var() {
  local file="$1"
  local key="$2"
  if [[ ! -f "${file}" ]]; then
    return 0
  fi
  awk -F= -v k="${key}" '
    $0 ~ /^[[:space:]]*#/ { next }
    $1 == k {
      val = substr($0, index($0, "=") + 1)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", val)
      gsub(/^["'\'']|["'\'']$/, "", val)
      print val
      exit
    }
  ' "${file}"
}

ensure_local_env() {
  ensure_state_dir
  local node_bin="$1"
  if [[ ! -f "${ENV_FILE}" ]]; then
    local tok
    tok="$("${node_bin}" -e 'process.stdout.write(require("node:crypto").randomBytes(32).toString("hex"))')"
    {
      echo "# Auto-generated local loopback DSH API Server configuration (0600)"
      echo "DSH_API_TOKEN=${tok}"
      if [[ -n "${DEEPSEEK_API_KEY:-}" ]]; then
        echo "DEEPSEEK_API_KEY=${DEEPSEEK_API_KEY}"
      fi
      if [[ -n "${DEEPSEEK_BASE_URL:-}" ]]; then
        echo "DEEPSEEK_BASE_URL=${DEEPSEEK_BASE_URL}"
      fi
    } > "${ENV_FILE}"
    chmod 600 "${ENV_FILE}"
  fi
}

is_pid_running() {
  local pid="$1"
  [[ "${pid}" =~ ^[0-9]+$ ]] && kill -0 "${pid}" 2>/dev/null
}

read_live_pid() {
  if [[ -f "${PID_FILE}" ]]; then
    local pid
    pid="$(tr -d '[:space:]' < "${PID_FILE}")"
    if is_pid_running "${pid}"; then
      echo "${pid}"
      return 0
    fi
  fi
  return 1
}

probe_health_ready() {
  local node_bin="$1"
  local url="http://${BIND_HOST}:${PORT}/healthz"
  "${node_bin}" -e '
    const url = process.argv[1];
    fetch(url, { signal: AbortSignal.timeout(1500) })
      .then((r) => r.ok ? r.json() : null)
      .then((j) => {
        if (j && j.ok) {
          process.stdout.write(j.ready ? "ready" : "starting");
          process.exit(0);
        }
        process.exit(1);
      })
      .catch(() => process.exit(1));
  ' "${url}" 2>/dev/null
}

print_status_json() {
  local node_bin
  node_bin="$(find_node_bin || true)"
  local pid=""
  pid="$(read_live_pid || true)"
  local running="false"
  local ready="false"
  if [[ -n "${pid}" ]]; then
    running="true"
  fi
  if [[ -n "${node_bin}" ]]; then
    local h
    h="$(probe_health_ready "${node_bin}" || true)"
    if [[ "${h}" == "ready" ]]; then
      running="true"
      ready="true"
    elif [[ "${h}" == "starting" ]]; then
      running="true"
    fi
  fi

  local tok
  tok="$(read_env_var "${ENV_FILE}" "DSH_API_TOKEN")"
  local has_token="false"
  if [[ "${#tok}" -ge 32 ]]; then
    has_token="true"
  fi

  local api_key="${DEEPSEEK_API_KEY:-}"
  if [[ -z "${api_key}" ]]; then
    api_key="$(read_env_var "${ENV_FILE}" "DEEPSEEK_API_KEY")"
  fi
  if [[ -z "${api_key}" && -f "${REPO_ROOT}/.env" ]]; then
    api_key="$(read_env_var "${REPO_ROOT}/.env" "DEEPSEEK_API_KEY")"
  fi
  local has_api_key="false"
  if [[ -n "${api_key}" ]]; then
    has_api_key="true"
  fi

  local pid_json="null"
  if [[ -n "${pid}" ]]; then
    pid_json="${pid}"
  fi

  if [[ -n "${node_bin}" ]]; then
    "${node_bin}" -e '
      console.log(JSON.stringify({
        running: process.argv[1] === "true",
        ready: process.argv[2] === "true",
        pid: process.argv[3] === "null" ? null : Number(process.argv[3]),
        port: Number(process.argv[4]),
        url: `http://127.0.0.1:${process.argv[4]}`,
        has_token: process.argv[5] === "true",
        has_api_key: process.argv[6] === "true",
        log_file: process.argv[7],
      }));
    ' "${running}" "${ready}" "${pid_json}" "${PORT}" "${has_token}" "${has_api_key}" "${LOG_FILE}"
  else
    printf '{"running":%s,"ready":%s,"pid":%s,"port":%s,"url":"http://127.0.0.1:%s","has_token":%s,"has_api_key":%s,"log_file":"%s"}\n' \
      "${running}" "${ready}" "${pid_json}" "${PORT}" "${PORT}" "${has_token}" "${has_api_key}" "${LOG_FILE}"
  fi
}

cmd_start() {
  local node_bin
  if ! node_bin="$(find_node_bin)"; then
    echo "[local-agent] ERROR: Node.js (>= 24) was not found on PATH or Homebrew." >&2
    exit 1
  fi

  local cli_bin="${REPO_ROOT}/apps/cli/lib/bin.js"
  if [[ ! -f "${cli_bin}" ]]; then
    echo "[local-agent] ERROR: ${cli_bin} is missing. Run 'pnpm run build:artifacts' in the DeepSeek Harness repo first." >&2
    exit 1
  fi

  ensure_local_env "${node_bin}"

  # If already healthy on the target loopback port, reuse cleanly.
  if probe_health_ready "${node_bin}" >/dev/null 2>&1; then
    print_status_json
    return 0
  fi

  local tok
  tok="$(read_env_var "${ENV_FILE}" "DSH_API_TOKEN")"
  if [[ "${#tok}" -lt 32 ]]; then
    echo "[local-agent] ERROR: DSH_API_TOKEN in ${ENV_FILE} must be at least 32 characters." >&2
    exit 1
  fi

  local api_key="${DEEPSEEK_API_KEY:-}"
  if [[ -z "${api_key}" ]]; then
    api_key="$(read_env_var "${ENV_FILE}" "DEEPSEEK_API_KEY")"
  fi
  if [[ -z "${api_key}" && -f "${REPO_ROOT}/.env" ]]; then
    api_key="$(read_env_var "${REPO_ROOT}/.env" "DEEPSEEK_API_KEY")"
  fi
  local base_url="${DEEPSEEK_BASE_URL:-}"
  if [[ -z "${base_url}" ]]; then
    base_url="$(read_env_var "${ENV_FILE}" "DEEPSEEK_BASE_URL")"
  fi
  if [[ -z "${base_url}" && -f "${REPO_ROOT}/.env" ]]; then
    base_url="$(read_env_var "${REPO_ROOT}/.env" "DEEPSEEK_BASE_URL")"
  fi

  export DSH_HOME="${DATA_DIR}"
  export DSH_API_TOKEN="${tok}"
  export DSH_HOST="${BIND_HOST}"
  export DSH_PORT="${PORT}"
  if [[ -n "${api_key}" ]]; then
    export DEEPSEEK_API_KEY="${api_key}"
  fi
  if [[ -n "${base_url}" ]]; then
    export DEEPSEEK_BASE_URL="${base_url}"
  fi

  "${node_bin}" "${STACK_DIR}/server/profile/init-profile.mjs" "${PROFILE}" >>"${LOG_FILE}" 2>&1

  if [[ ! -d "${WORKSPACE_ROOT}" ]]; then
    WORKSPACE_ROOT="${HOME}"
  fi

  (
    cd "${WORKSPACE_ROOT}"
    nohup "${node_bin}" \
      "${cli_bin}" \
      --profile "${PROFILE}" \
      --patch "${REPO_ROOT}/packages/bundle/web-app/presets/standard.patch.yml" \
      --patch "${REPO_ROOT}/packages/bundle/web-app/presets/chat.patch.yml" \
      --patch "${REPO_ROOT}/packages/bundle/web-app/presets/ptc.patch.yml" \
      --patch "${REPO_ROOT}/packages/bundle/web-app/presets/minimal.patch.yml" \
      --patch "${REPO_ROOT}/packages/bundle/web-app/presets/cordis.patch.yml" \
      --host "${BIND_HOST}" \
      --port "${PORT}" \
      --no-open \
      --trusted-host 127.0.0.1 \
      --trusted-host localhost \
      </dev/null >>"${LOG_FILE}" 2>&1 &
    echo "$!" > "${PID_FILE}"
  )

  local started_pid
  started_pid="$(cat "${PID_FILE}")"
  local attempt=0
  while [[ "${attempt}" -lt 40 ]]; do
    if ! is_pid_running "${started_pid}"; then
      rm -f "${PID_FILE}"
      echo "[local-agent] ERROR: local server exited prematurely. Check ${LOG_FILE}" >&2
      tail -n 20 "${LOG_FILE}" >&2 || true
      exit 1
    fi
    if [[ "$(probe_health_ready "${node_bin}" || true)" == "ready" ]]; then
      print_status_json
      return 0
    fi
    sleep 0.5
    attempt=$((attempt + 1))
  done

  echo "[local-agent] ERROR: timed out waiting for http://${BIND_HOST}:${PORT}/healthz. Check ${LOG_FILE}" >&2
  exit 1
}

cmd_stop() {
  local pid=""
  pid="$(read_live_pid || true)"
  if [[ -n "${pid}" ]]; then
    kill -TERM "${pid}" 2>/dev/null || true
    local wait_i=0
    while [[ "${wait_i}" -lt 20 ]]; do
      if ! is_pid_running "${pid}"; then
        break
      fi
      sleep 0.25
      wait_i=$((wait_i + 1))
    done
    if is_pid_running "${pid}"; then
      kill -KILL "${pid}" 2>/dev/null || true
    fi
  fi
  rm -f "${PID_FILE}"
  print_status_json
}

cmd_token() {
  local node_bin
  if ! node_bin="$(find_node_bin)"; then
    echo "[local-agent] ERROR: Node.js was not found." >&2
    exit 1
  fi
  ensure_local_env "${node_bin}"
  local tok
  tok="$(read_env_var "${ENV_FILE}" "DSH_API_TOKEN")"
  if [[ -z "${tok}" ]]; then
    echo "[local-agent] ERROR: DSH_API_TOKEN not found in ${ENV_FILE}" >&2
    exit 1
  fi
  printf '%s\n' "${tok}"
}

cmd_logs() {
  if [[ -f "${LOG_FILE}" ]]; then
    tail -n 80 "${LOG_FILE}"
  else
    echo "(no log file at ${LOG_FILE} yet)"
  fi
}

if [[ "$#" -lt 1 ]]; then
  usage
  exit 1
fi

COMMAND="$1"
shift

case "${COMMAND}" in
  -h|--help)
    usage
    exit 0
    ;;
esac

while [[ "$#" -gt 0 ]]; do
  case "$1" in
    --port)
      PORT="${2:-}"
      shift 2
      ;;
    --workspace)
      WORKSPACE_ROOT="${2:-}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "[local-agent] ERROR: unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if ! [[ "${PORT}" =~ ^[0-9]+$ ]] || [[ "${PORT}" -lt 1024 || "${PORT}" -gt 65535 ]]; then
  echo "[local-agent] ERROR: --port must be a non-privileged TCP port (1024..65535), got: ${PORT}" >&2
  exit 1
fi

case "${COMMAND}" in
  start) cmd_start ;;
  stop) cmd_stop ;;
  status) print_status_json ;;
  token) cmd_token ;;
  logs) cmd_logs ;;
  *)
    echo "[local-agent] ERROR: unknown command: ${COMMAND}" >&2
    usage >&2
    exit 1
    ;;
esac
