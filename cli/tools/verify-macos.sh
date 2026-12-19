#!/usr/bin/env bash
# Check that macOS programs carry our Developer ID signature, with the hardened runtime and a secure
# timestamp, that Apple has notarized them, and that one for this Mac runs as a download. It needs no
# credential, and a Mac that reaches Apple.
#
#     verify-macos.sh [--not-notarized-yet | --without-running] PROGRAM...
#
# A program holds code of every crate it was built from, so `--without-running` is for a machine that
# has a credential.
set -euo pipefail

signer="Marc-Antoine Courteau"
team=56WMU6GKFB

notarized=true run=true
case "${1:-}" in
  --not-notarized-yet) notarized=false; shift ;;
  --without-running) run=false; shift ;;
esac
[ $# -gt 0 ] \
  || { echo "usage: $0 [--not-notarized-yet | --without-running] PROGRAM..." >&2; exit 2; }

fail() {
  echo "verify-macos: FAIL $1" >&2
  exit 1
}

# An Apple root, the Developer ID intermediate, a Developer ID Application leaf, and the name and the
# team in it: another developer can have the same name.
# Without this, `codesign --verify` accepts any certificate, one that somebody made with our name
# included. The tests put another requirement in its place, to reach the checks after it.
requirement=${REQUIREMENT:-"anchor apple generic\
 and certificate 1[field.1.2.840.113635.100.6.2.6] exists\
 and certificate leaf[field.1.2.840.113635.100.6.1.13] exists\
 and certificate leaf[subject.O] = \"$signer\"\
 and certificate leaf[subject.OU] = \"$team\""}

for program in "$@"; do
  codesign --verify --strict --verbose=2 "$program" \
    || fail "$program: it is not signed, or it was altered since"
  codesign --verify --strict -R="$requirement" "$program" \
    || fail "$program: it is not signed with the Developer ID of $signer"

  # Notarization asks for both, and rejects a program without them minutes later.
  info="$(codesign --display --verbose=4 "$program" 2>&1)"
  grep -q '^CodeDirectory .*flags=.*runtime' <<<"$info" \
    || fail "$program: the hardened runtime is off"
  # `Signed Time=` takes its place when the time is that of this machine's clock, and such a signature
  # ends with the certificate.
  grep -q '^Timestamp=' <<<"$info" || fail "$program: it has no secure timestamp"

  "$notarized" || { echo "verify-macos: $program is signed"; continue; }

  # `--type open` with this context is the assessment that answers for a bare file: `--type execute`
  # rejects everything that is not an application, Apple's own programs included. The ticket cannot
  # be stapled to a bare program, so this asks Apple for it, as a user's machine does.
  assessment="$(spctl --assess --type open --context context:primary-signature \
                  --ignore-cache --no-cache --verbose=2 "$program" 2>&1)" \
    || fail "$program: Gatekeeper rejects it: $assessment"
  grep -q 'source=Notarized Developer ID' <<<"$assessment" \
    || fail "$program: it is not notarized: $assessment"

  # What a browser downloads is quarantined, and the system kills a quarantined program it does not
  # accept. Only a signal tells, since the program may end with any status of its own.
  if "$run" && grep -qw "$(uname -m)" <<<"$(lipo -archs "$program")"; then
    scratch="$(mktemp -d)"
    cp "$program" "$scratch/program"
    chmod +x "$scratch/program"
    xattr -w com.apple.quarantine \
      "0081;$(printf '%x' "$(date +%s)");Safari;$(uuidgen)" "$scratch/program"
    status=0
    "$scratch/program" --version >/dev/null 2>&1 || status=$?
    rm -r "$scratch"
    [ "$status" -lt 128 ] || fail "$program: macOS killed it (signal $((status - 128))) as a download"
  fi
  echo "verify-macos: $program is signed and notarized"
done
