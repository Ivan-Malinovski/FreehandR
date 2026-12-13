#!/bin/bash
# Only for a fresh hosted Mac runner. Keep the signing keychain and notary credentials out of the checkout.
set -euo pipefail
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted && "$(uname -m)" == arm64 ]] || exit 1
: "${APPLE_TEAM_ID:?}" "${APPLE_API_KEY_ID:?}" "${APPLE_API_ISSUER:?}"
: "${APPLE_CERTIFICATE_BASE64:?}" "${APPLE_CERTIFICATE_PASSWORD:?}" "${APPLE_API_KEY_BASE64:?}"
umask 077
scratch="$(mktemp -d "$RUNNER_TEMP/signing.XXXXXX")"
keychain="$scratch/signing.keychain-db"
cleanup() {
    security delete-keychain "$keychain" >/dev/null 2>&1 || true
    rm -rf "$scratch"
}
trap cleanup EXIT
export APPLE_API_KEY="$scratch/AuthKey.p8"
printf '%s' "$APPLE_API_KEY_BASE64" | base64 -D > "$APPLE_API_KEY"
printf '%s' "$APPLE_CERTIFICATE_BASE64" | base64 -D > "$scratch/certificate.p12"
unset APPLE_CERTIFICATE_BASE64 APPLE_API_KEY_BASE64
password="$(openssl rand -hex 32)"
security create-keychain -p "$password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$scratch/certificate.p12" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign -k "$keychain"
unset APPLE_CERTIFICATE_PASSWORD
rm "$scratch/certificate.p12"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
security list-keychains -d user -s "$keychain"
umask 022
scripts/release.sh --notarize
