#!/bin/bash
# Submit a signed disk image to Apple, wait for acceptance and staple the ticket.
#
#   scripts/notarize.sh <image.dmg> [submit|wait]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=release-lib.sh
. "$ROOT/scripts/release-lib.sh"

image="${1:-}"
[[ -f "$image" ]] || fh_die "usage: scripts/notarize.sh <image.dmg> [submit|wait]"
fh_load_signing_env "$ROOT"
codesign --verify --strict "$image"
credentials=()
if lines="$(fh_notary_credentials)"; then
    while IFS= read -r line; do credentials+=("$line"); done <<<"$lines"
else
    fh_die "no notary credentials: copy scripts/notarize.env.example to .env.notarize, or set FH_NOTARIZE_ENV"
fi

# In CI the wait job can be retried without rebuilding or resubmitting the image.
mode="${2:-both}"
case "$mode" in
    both|submit)
        fh_say "Submitting to Apple"
        result="$(xcrun notarytool submit "$image" "${credentials[@]}" --no-s3-acceleration --output-format json)"
        submission="$(plutil -extract id raw -o - - <<<"$result")"
        [[ "$submission" =~ ^[a-fA-F0-9-]{36}$ ]] || fh_die "invalid notary submission ID"
        fh_say "Notary submission: $submission"
        if [[ "$mode" == submit ]]; then
            echo "submission=$submission" >> "${GITHUB_OUTPUT:?}"
            exit 0
        fi ;;
    wait) submission="${SUBMISSION_ID:?}" ;;
    *) fh_die "expected submit or wait" ;;
esac
fh_say "Waiting for Apple"
result="$(xcrun notarytool wait "$submission" "${credentials[@]}" --output-format json --timeout 30m)"
status="$(plutil -extract status raw -o - - <<<"$result")"
[[ "$status" == Accepted ]] || fh_die "Apple notarization status: $status"
fh_say "Stapling"
xcrun stapler staple "$image"
xcrun stapler validate "$image"
spctl --assess --type open --context context:primary-signature -v "$image"
fh_say "Notarized $image"
