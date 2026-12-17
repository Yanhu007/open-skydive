#!/usr/bin/env bash
# Creates a local self-signed macOS code-signing identity (`open-skydive-local`) so
# developer rebuilds of `skydive-desktop` preserve Screen Recording, Accessibility, and
# Input Monitoring TCC grants instead of invalidating them on every ad-hoc build.
set -euo pipefail

IDENTITY="${SKYDIVE_LOCAL_IDENTITY:-open-skydive-local}"
KEYCHAIN="${HOME}/Library/Keychains/login.keychain-db"

if security find-identity -v -p codesigning "${KEYCHAIN}" | grep -q "\"${IDENTITY}\""; then
  echo "Local signing identity '${IDENTITY}' already exists."
else
  TMPDIR_CERT="$(mktemp -d)"
  trap 'rm -rf "${TMPDIR_CERT}"' EXIT
  cat > "${TMPDIR_CERT}/cert.cfg" <<EOF
[ req ]
distinguished_name = dn
x509_extensions = ext
prompt = no

[ dn ]
CN = ${IDENTITY}

[ ext ]
keyUsage = digitalSignature
extendedKeyUsage = codeSigning
basicConstraints = CA:FALSE
EOF
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -keyout "${TMPDIR_CERT}/key.pem" \
    -out "${TMPDIR_CERT}/cert.pem" \
    -config "${TMPDIR_CERT}/cert.cfg"
  openssl pkcs12 -export -legacy \
    -inkey "${TMPDIR_CERT}/key.pem" \
    -in "${TMPDIR_CERT}/cert.pem" \
    -out "${TMPDIR_CERT}/id.p12" \
    -passout pass:skydive
  security import "${TMPDIR_CERT}/id.p12" -k "${KEYCHAIN}" -P skydive -T /usr/bin/codesign
  echo "Created local signing identity '${IDENTITY}' in ${KEYCHAIN}."
fi

if [[ $# -ge 1 ]]; then
  codesign --force --deep --sign "${IDENTITY}" "$1"
  echo "Signed $1 with '${IDENTITY}'."
fi
