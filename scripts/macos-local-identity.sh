#!/usr/bin/env bash
# Local development only. Desktop TCC and lab Keychain grants use separate identities.
set -euo pipefail

IDENTITY="${SKYDIVE_LOCAL_IDENTITY:-open-skydive-local}"
KEYCHAIN="${HOME}/Library/Keychains/login.keychain-db"
LAB_ID="dev.open-skydive.lab.local"
development_signer=""

die() { echo "$*" >&2; exit 1; }

case "${1:-}" in
  --init-lab|--lab)
    IDENTITY="open-skydive-lab-local"
    if [[ -n "${SKYDIVE_LAB_DEVELOPMENT_SHA1+x}" ]]; then
      development_signer="$SKYDIVE_LAB_DEVELOPMENT_SHA1"
      [[ "$development_signer" =~ ^[[:xdigit:]]{40}$ ]] ||
        die "Specify the full fingerprint of an approved Apple Development identity."
    fi
    if [[ "$1" == --init-lab ]]; then
      [[ $# == 1 ]] || die "Usage: $0 --init-lab"
    else
      [[ $# == 3 && "$3" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] ||
        die "Usage: $0 --lab TRUSTED_LAB_BINARY NEW_SLOT"
      [[ -f "$2" && -x "$2" && -O "$2" && ! -L "$2" ]] ||
        die "Expected an executable you own, not a directory or symlink."
      input="$2"
      [[ "$input" == /* ]] || input="$PWD/$input"
      /usr/bin/file -b "$input" | /usr/bin/grep -E '^Mach-O .*executable' >/dev/null ||
        die "Expected a native skydive-lab executable."
      # Frozen copies can be renamed; check Cargo's original identifier.
      if [[ "${input##*/}" != skydive-lab ]]; then
        /usr/bin/codesign -dv "$input" 2>&1 | /usr/bin/grep -E '^Identifier=skydive_lab-[[:xdigit:]]+$' >/dev/null ||
          die "Expected a trusted skydive-lab build."
      fi
    fi
    ;;
  -*) die "Usage: $0 [DESKTOP_BUNDLE] | --init-lab | --lab TRUSTED_LAB_BINARY NEW_SLOT" ;;
esac

find_signer() {
  if [[ -n "$development_signer" ]]; then
    /usr/bin/security find-identity -v -p codesigning "$KEYCHAIN" |
      /usr/bin/awk -v hash="$development_signer" \
        'toupper($2) == toupper(hash) && /"Apple Development: / { print $2 }'
    return
  fi
  # Locally self-signed identities need not be trusted system roots. Match
  # the exact name and use the certificate fingerprint, never a substring.
  /usr/bin/security find-identity -p codesigning "$KEYCHAIN" |
    /usr/bin/awk -v name="$IDENTITY" '{ split($0, fields, "\""); if (fields[2] == name) print $2 }' |
    /usr/bin/sort -u
}

create_signer() (
  umask 077
  local tmp
  tmp="$(mktemp -d)"
  trap 'rm -f "$tmp/cert.cfg" "$tmp/key.pem" "$tmp/cert.pem" "$tmp/identity.pem"; rmdir "$tmp"' EXIT
  cat > "$tmp/cert.cfg" <<EOF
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
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 3650 \
    -keyout "$tmp/key.pem" -out "$tmp/cert.pem" -config "$tmp/cert.cfg"
  cat "$tmp/cert.pem" "$tmp/key.pem" > "$tmp/identity.pem"
  /usr/bin/security import "$tmp/identity.pem" -f pemseq -k "$KEYCHAIN" -T /usr/bin/codesign "$@"
)

signer="$(find_signer)"
if [[ -z "$signer" ]]; then
  [[ -z "$development_signer" ]] || die "The selected Apple Development identity is not available."
  [[ "${1:-}" != --lab ]] || die "No lab signing identity. Run: bash $0 --init-lab"
  if [[ "${1:-}" == --init-lab ]]; then
    create_signer -x
  else
    create_signer
  fi
  signer="$(find_signer)"
fi
[[ "$signer" =~ ^[[:xdigit:]]{40}$ ]] || die "Expected exactly one signing identity named '$IDENTITY'."

if [[ "${1:-}" == --lab ]]; then
  umask 077
  base="$(cd "$(dirname "$0")/.." && pwd -P)/.skydive-local"
  for dir in "$base" "$base/signed-lab"; do
    [[ -d "$dir" ]] || mkdir "$dir"
    [[ -O "$dir" && ! -L "$dir" ]] || die "Unsafe staging directory: $dir"
  done
  slot="$base/signed-lab/$3"
  mkdir "$slot" || die "Use a new lab slot; existing builds are never replaced."
  lab="$slot/skydive-lab"
  trap 'rm -f "$lab"; rmdir "$slot"' EXIT
  /usr/bin/install -m 700 "$input" "$lab"
  requirement="identifier \"$LAB_ID\" and certificate leaf = H\"$signer\""
  [[ -z "$development_signer" ]] || requirement="anchor apple generic and $requirement"
  /usr/bin/codesign --force --timestamp=none --keychain "$KEYCHAIN" --sign "$signer" \
    --identifier "$LAB_ID" -r="designated => $requirement" "$lab"
  /usr/bin/codesign --verify --strict -R="$requirement" "$lab"
  trap - EXIT
  printf '%s\n' "$lab"
elif [[ $# -ge 1 && "$1" != --init-lab ]]; then
  /usr/bin/codesign --force --deep --keychain "$KEYCHAIN" --sign "$signer" "$1"
  echo "Signed $1 with '${IDENTITY}'."
elif [[ -n "$development_signer" ]]; then
  echo "Selected Apple Development identity is available."
else
  echo "Local signing identity '$IDENTITY' is ready."
fi
