#!/usr/bin/env bash
# Sign Windows programs in place with Azure Artifact Signing, and verify them.
#
#     sign-windows.sh PROGRAM...
#
# It runs on Linux, where jsign speaks to the signing service: Microsoft's own tools run on Windows
# alone. There is no stored secret. The session of `az`, which `azure/login` opens with the identity
# of the job, gives a token that lives for minutes. SIGN_ENDPOINT is the address of the service, and
# SIGN_ALIAS is ACCOUNT/PROFILE, the certificate profile in it.
set -euo pipefail

# Dependabot cannot update these two: take both from https://github.com/ebourg/jsign/releases.
jsign_version=7.7
jsign_sha256=61045bff112a523422fc0a8aa90b45c3606666608ad07b180809adc25dea4db1

# A certificate of the service lives for 72 hours, and a signature without a timestamp ends with it.
timestamps=http://timestamp.acs.microsoft.com

tools="$(cd "$(dirname "$0")" && pwd)"
[ $# -gt 0 ] || { echo "usage: $0 PROGRAM..." >&2; exit 2; }
: "${SIGN_ENDPOINT:?is not set}" "${SIGN_ALIAS:?is not set}"
for program in "$@"; do
  [ -f "$program" ] || { echo "sign-windows: FAIL $program is missing" >&2; exit 1; }
done

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
curl --fail --silent --show-error --retry 3 --location --output "$scratch/jsign.jar" \
  "https://github.com/ebourg/jsign/releases/download/$jsign_version/jsign-$jsign_version.jar"
echo "$jsign_sha256  $scratch/jsign.jar" | shasum -a 256 --check --quiet

# Without a slash at the end: the service refuses the token of an address that has one, as if the
# identity lacked the right to sign.
AZ_TOKEN="$(az account get-access-token --resource https://codesigning.azure.net \
  --query accessToken --output tsv)"
[ -n "$AZ_TOKEN" ] || { echo "sign-windows: FAIL az gave no token" >&2; exit 1; }
export AZ_TOKEN

for program in "$@"; do
  # jsign reads the token from the variable it is told of, so it is on no command line.
  java -jar "$scratch/jsign.jar" --storetype TRUSTEDSIGNING --keystore "$SIGN_ENDPOINT" \
    --storepass env:AZ_TOKEN --alias "$SIGN_ALIAS" --alg SHA-256 \
    --tsaurl "$timestamps" --tsmode RFC3161 "$program"
done
unset AZ_TOKEN
"$tools/verify-windows.sh" "$@"
