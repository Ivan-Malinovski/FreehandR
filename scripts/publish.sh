#!/bin/bash
# Release the app on GitHub: a notarized disk image on the release v<version> of $FH_GH_REPO.
#
#   scripts/publish.sh
#
# Every change must be committed and pushed first: the tag names the commit the image was built from. Set
# FH_SKIP_TAP=0 to also update a configured Homebrew tap after a public release.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=release-lib.sh
. "$ROOT/scripts/release-lib.sh"

gh auth status >/dev/null 2>&1 || [[ -n "${GH_TOKEN:-}" ]] || fh_die "gh is not logged in: run gh auth login"
gh repo view "$FH_GH_REPO" >/dev/null 2>&1 || fh_die "cannot see $FH_GH_REPO"
fh_check_pushed "$ROOT"

FH_RELEASE_REPO="$FH_GH_REPO" "$ROOT/scripts/release.sh" --notarize

"$ROOT/scripts/github-release.sh" repository macos

if [[ "${FH_SKIP_TAP:-1}" != "1" ]]; then
    FH_DOWNLOADS_REPO="$FH_GH_REPO" "$ROOT/scripts/update-tap.sh"
fi
