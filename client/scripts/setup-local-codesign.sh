#!/usr/bin/env bash
set -euo pipefail

# Optional helper to check or create a personal self-signed macOS Code Signing
# certificate in the login keychain so local rebuilds of `DSH Desktop.app` keep
# a stable designated requirement and avoid repeated macOS Keychain prompts.

CERT_NAME="${DSH_LOCAL_CERT_NAME:-DSH Desktop Local Dev}"
ACTION="check"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) ACTION="check"; shift ;;
    --create) ACTION="create"; shift ;;
    --name)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --name requires a certificate common name" >&2
        exit 2
      fi
      CERT_NAME="$2"
      shift 2
      ;;
    -h|--help)
      cat <<EOF
Usage: $0 [--check | --create] [--name <CommonName>]

Modes:
  --check   Verify whether local code-signing identity "${CERT_NAME}" exists (default).
  --create  Generate a 10-year self-signed Code Signing cert and import it into login.keychain-db.
EOF
      exit 0
      ;;
    *)
      echo "ERROR: unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "[codesign-local] ERROR: macOS only" >&2
  exit 1
fi

find_identity() {
  security find-identity -v -p codesigning 2>/dev/null | grep -F "\"${CERT_NAME}\"" || true
}

if [[ "${ACTION}" == "check" ]]; then
  MATCH="$(find_identity)"
  if [[ -n "${MATCH}" ]]; then
    echo "[codesign-local] found valid local signing identity:"
    echo "${MATCH}"
    exit 0
  fi
  echo "[codesign-local] identity \"${CERT_NAME}\" not found in valid codesigning identities."
  echo "[codesign-local] run: bash $0 --create"
  exit 1
fi

EXISTING="$(find_identity)"
if [[ -n "${EXISTING}" ]]; then
  echo "[codesign-local] identity already exists and is valid:"
  echo "${EXISTING}"
  exit 0
fi

WORK_DIR="$(mktemp -d "/tmp/dsh-local-cert.XXXXXX")"
chmod 700 "${WORK_DIR}"
trap 'rm -rf "${WORK_DIR}"' EXIT

CFG="${WORK_DIR}/openssl.cnf"
KEY="${WORK_DIR}/cert.key"
CRT="${WORK_DIR}/cert.crt"
P12="${WORK_DIR}/cert.p12"
PASS="$(openssl rand -hex 24)"

cat > "${CFG}" <<EOF
[req]
distinguished_name = req_dn
x509_extensions = v3_codesign
prompt = no

[req_dn]
CN = ${CERT_NAME}
O = DSH Local Development

[v3_codesign]
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
basicConstraints = critical, CA:false
subjectKeyIdentifier = hash
EOF

echo "[codesign-local] generating RSA-2048 self-signed code signing certificate (${CERT_NAME})..."
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout "${KEY}" \
  -out "${CRT}" \
  -days 3650 \
  -config "${CFG}" >/dev/null 2>&1

openssl pkcs12 -export \
  -out "${P12}" \
  -inkey "${KEY}" \
  -in "${CRT}" \
  -passout "pass:${PASS}" >/dev/null 2>&1

LOGIN_KEYCHAIN="${HOME}/Library/Keychains/login.keychain-db"
echo "[codesign-local] importing certificate into ${LOGIN_KEYCHAIN}..."
security import "${P12}" \
  -k "${LOGIN_KEYCHAIN}" \
  -P "${PASS}" \
  -T /usr/bin/codesign \
  -T /usr/bin/security >/dev/null

echo "[codesign-local] marking certificate trusted for Code Signing (macOS may prompt for login password)..."
if security add-trusted-cert -d -r trustRoot -p codeSign -k "${LOGIN_KEYCHAIN}" "${CRT}"; then
  echo "[codesign-local] certificate trusted and ready:"
  find_identity
  echo "[codesign-local] future runs of bundle-macos.sh will automatically sign with \"${CERT_NAME}\"."
else
  echo "[codesign-local] WARNING: certificate imported into login keychain, but trust step was cancelled or failed." >&2
  echo "[codesign-local] Open Keychain Access -> login -> Certificates -> \"${CERT_NAME}\" -> Trust -> Code Signing -> Always Trust." >&2
  exit 1
fi
