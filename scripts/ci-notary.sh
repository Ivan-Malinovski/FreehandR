#!/bin/bash
# Only the notarization jobs receive the App Store Connect key, never the build or signing jobs.
set -euo pipefail
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted && "$(uname -m)" == arm64 ]] || exit 1
: "${APPLE_API_KEY_ID:?}" "${APPLE_API_ISSUER:?}" "${APPLE_API_KEY_BASE64:?}"
umask 077
scratch="$(mktemp -d "$RUNNER_TEMP/notary.XXXXXX")"
trap 'rm -rf "$scratch"' EXIT
export APPLE_API_KEY="$scratch/AuthKey_$APPLE_API_KEY_ID.p8"
printf '%s' "$APPLE_API_KEY_BASE64" | base64 -D > "$APPLE_API_KEY"
unset APPLE_API_KEY_BASE64
xcrun notarytool --version
images=(dist/*.dmg)
[[ ${#images[@]} == 1 && -f "${images[0]}" ]] || exit 1
scripts/notarize.sh "${images[0]}" "${1:?}"
