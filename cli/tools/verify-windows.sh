#!/usr/bin/env bash
# Check that Windows programs carry our Artifact Signing signature and a timestamp. It runs
# anywhere, with osslsigncode 2.9 or later.
#
#     verify-windows.sh PROGRAM...
#
# Both chains, of the signature and of the timestamp, must end at "Microsoft Identity Verification
# Root Certificate Authority 2020", whose certificate is beside this script (its SHA-256 fingerprint
# is 53:67:F2:0C:7A:DE:0E:2B:CA:79:09:15:05:6D:08:6B:72:0C:33:C1:FA:2A:26:61:AC:F7:87:E3:29:2E:12:70).
# Windows trusts that root and Linux does not know it. As no other root is accepted, a certificate
# that somebody made with our name fails here.
#
# Revocation is not looked at: osslsigncode cannot read what Microsoft serves, and there is nothing
# to revoke seconds after signing.
set -euo pipefail

signer="Marc-Antoine Courteau"
# The tests have an authority of their own.
root=${ROOT_CERTIFICATE:-$(cd "$(dirname "$0")" && pwd)/microsoft-identity-verification-root-2020.pem}

[ $# -gt 0 ] || { echo "usage: $0 PROGRAM..." >&2; exit 2; }

for program in "$@"; do
  status=0
  report="$(osslsigncode verify -CAfile "$root" -TSA-CAfile "$root" -ignore-crl \
              -in "$program" 2>&1)" || status=$?
  fail() {
    printf '%s\n' "$report" >&2
    echo "verify-windows: FAIL $program: $1" >&2
    exit 1
  }
  # Whether the report has a line, which may end in blanks.
  says() { grep -qE "^$1[[:space:]]*\$" <<<"$report"; }

  [ "$status" -eq 0 ] || fail "it is not signed, it was altered since, or another root vouches for it"
  says 'Signature verification: ok' || fail "the signature does not verify"
  # The line is missing when the timestamp is.
  says 'Timestamp Server Signature verification: ok' || fail "it has no timestamp"

  # The first "Signer #0" is whose program it is. Later ones belong to the chains.
  field() {
    awk -v name="$1" '!seen && /Signer #0:/ { seen = 1; next }
      seen && index($0, name) { sub("^[[:space:]]*" name "[[:space:]]*", ""); print; exit }' \
      <<<"$report"
  }
  subject="$(field "Subject:")"
  issuer="$(field "Issuer :")"
  case "$subject" in
    "CN=$signer,O=$signer,"*",C=CA") ;;
    *) fail "it is signed by '$subject'" ;;
  esac
  # Microsoft issues from several authorities of this name, and changes them.
  case "$issuer" in
    "CN=Microsoft ID Verified CS "*",O=Microsoft Corporation,C=US") ;;
    *) fail "its certificate was issued by '$issuer'" ;;
  esac
  echo "verify-windows: $program is signed, and timestamped$(sed -n \
    's/^[[:space:]]*Timestamp time:/,/p' <<<"$report" | head -n 1)"
done
