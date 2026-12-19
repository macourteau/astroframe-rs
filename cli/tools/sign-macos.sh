#!/usr/bin/env bash
# Sign macOS programs in place with the Developer ID certificate, have Apple notarize them, and
# verify both.
#
#     sign-macos.sh PROGRAM...
#
# The programs are bare executables, so the notarization ticket is not stapled: `stapler` takes disk
# images, installer packages and bundles alone, and fails on a bare file with "Error 73". macOS looks
# the ticket up at Apple instead, the first time a downloaded program runs.
#
# Nothing here is traced, and no password is an argument of a program, where other processes could
# read it: `security` takes its commands on standard input. The key and issuer IDs that `notarytool`
# is given name a key and do not open anything.
set -euo pipefail

tools="$(cd "$(dirname "$0")" && pwd)"
step() { echo "==> $*"; }
fail() {
  echo "sign-macos: FAIL $1" >&2
  exit 1
}

[ $# -gt 0 ] || { echo "usage: $0 PROGRAM..." >&2; exit 2; }
for name in MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_P12_PASSWORD APPLE_API_KEY_P8_BASE64 \
            APPLE_API_KEY_ID APPLE_API_ISSUER_ID APPLE_TEAM_ID; do
  [ -n "${!name:-}" ] || fail "$name is not set"
done
certificate=$MACOS_CERTIFICATE_P12_BASE64
certificate_password=$MACOS_CERTIFICATE_P12_PASSWORD
api_key=$APPLE_API_KEY_P8_BASE64
# The programs that this script starts have no use for them.
unset MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_P12_PASSWORD APPLE_API_KEY_P8_BASE64

for program in "$@"; do
  [ -f "$program" ] || fail "$program is missing"
  # The artifact storage of CI keeps no mode.
  chmod +x "$program"
  echo "    $program: $(lipo -archs "$program")"
done

umask 077
scratch="$(mktemp -d)"
keychain="$scratch/signing.keychain-db"
trap 'security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$scratch"' EXIT

# One command of `security`, given on standard input. It ends with the status of the command.
keychain_command() { printf '%s\n' "$*" | security -i; }
quoted() {
  local value=${1//\\/\\\\}
  printf '"%s"' "${value//\"/\\\"}"
}

step "importing the certificate into a keychain made for this run"
password="$(LC_ALL=C head -c 512 /dev/urandom | LC_ALL=C tr -dc 'A-Za-z0-9' | cut -c1-40)"
printf '%s' "$certificate" | base64 --decode >"$scratch/certificate.p12"
[ -s "$scratch/certificate.p12" ] || fail "MACOS_CERTIFICATE_P12_BASE64 decodes to nothing"
keychain_command "create-keychain -p $password $keychain"
keychain_command "set-keychain-settings -lut 21600 $keychain"
keychain_command "unlock-keychain -p $password $keychain"
keychain_command "import $scratch/certificate.p12 -k $keychain -P $(quoted "$certificate_password")" \
  "-f pkcs12 -T /usr/bin/codesign -T /usr/bin/security" \
  || fail "the certificate cannot be imported: is MACOS_CERTIFICATE_P12_PASSWORD its password?"
# Without the partition list, the first use of the key asks a question that nobody can answer.
keychain_command "set-key-partition-list -S apple-tool:,apple:,codesign: -s -k $password $keychain" \
  >/dev/null

# The certificate arrives without the ones that issued it, and a machine without them finds
# "0 valid identities". They are compared with checksums, so that nothing else gets in.
apple_certificate() { # URL CHECKSUM
  curl --fail --silent --show-error --retry 3 --location --output "$scratch/apple.cer" "$1"
  echo "$2  $scratch/apple.cer" | shasum -a 256 --check --status || fail "$1 is not what it was"
  # A machine that has it already says so and fails.
  security import "$scratch/apple.cer" -k "$keychain" >"$scratch/import.log" 2>&1 \
    || grep -q 'already exists' "$scratch/import.log" \
    || fail "$(cat "$scratch/import.log")"
}
apple_certificate https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer \
  f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a
apple_certificate https://www.apple.com/appleca/AppleIncRootCertificate.cer \
  b0b1730ecbc7ff4505142c49f1295e6eda6bcaed7e2c68c5be91b5a11001f024

# codesign finds no chain to Apple's root unless this keychain and the system's are on the search list,
# and can fail with "errSecInternalComponent" unless this one is the default. Both are settings of
# the user, so a machine that is not thrown away afterwards keeps its own.
if [ "${GITHUB_ACTIONS:-}" = true ]; then
  searched=(/Library/Keychains/System.keychain
            /System/Library/Keychains/SystemRootCertificates.keychain)
  while IFS= read -r line; do
    line="${line#"${line%%[![:space:]]*}"}"
    searched+=("$(tr -d '"' <<<"$line")")
  done < <(security list-keychains -d user)
  security default-keychain -d user -s "$keychain"
  security list-keychains -d user -s "$keychain" "${searched[@]}"
fi

# Asking for the identity is the test that the key came with the certificate and that the chain holds.
identity="$(security find-identity -v -p codesigning "$keychain" \
  | awk -F'"' '/Developer ID Application/ { print $2; exit }' || true)"
if [ -z "$identity" ]; then
  security find-identity -p codesigning "$keychain" >&2 || true
  fail "the certificate is not a valid Developer ID Application identity"
fi
[[ "$identity" == *"($APPLE_TEAM_ID)" ]] || fail "the certificate is not of the team APPLE_TEAM_ID"

step "signing"
for program in "$@"; do
  # `--force` replaces the linker's own signature, without which Apple silicon runs nothing.
  if ! codesign --force --timestamp --options runtime \
       --keychain "$keychain" --sign "$identity" "$program"; then
    echo "signing $program failed. Apple's timestamp service answers: $(curl --silent \
      --output /dev/null --write-out '%{http_code}' --max-time 20 http://timestamp.apple.com/ts01 \
      || echo nothing)" >&2
    exit 1
  fi
done
"$tools/verify-macos.sh" --not-notarized-yet "$@"

step "notarizing"
printf '%s' "$api_key" | base64 --decode >"$scratch/key.p8"
[ -s "$scratch/key.p8" ] || fail "APPLE_API_KEY_P8_BASE64 decodes to nothing"
notary() {
  xcrun notarytool "$@" --key "$scratch/key.p8" --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER_ID"
}
answer() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get(sys.argv[2], ""))' \
  "$scratch/submission.json" "$1"; }

# One submission: Apple gives a ticket to every program in the archive.
mkdir "$scratch/programs"
count=0
for program in "$@"; do
  count=$((count + 1))
  cp "$program" "$scratch/programs/$count-$(basename "$program")"
done
ditto -c -k "$scratch/programs" "$scratch/programs.zip"
notary submit "$scratch/programs.zip" --wait --timeout 45m --output-format json \
  >"$scratch/submission.json" || true
cat "$scratch/submission.json"
submission="$(answer id)"
# On a rejection, the log is all that says why.
[ -z "$submission" ] || notary log "$submission" || true
[ "$(answer status)" = Accepted ] || fail "Apple did not accept the programs"

# The credentials are still on this machine. The job that makes the packages runs the program.
"$tools/verify-macos.sh" --without-running "$@"
