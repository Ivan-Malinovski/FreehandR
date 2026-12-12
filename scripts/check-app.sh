#!/bin/bash
# Check a finished native or workbench macOS bundle without opening a window or contacting a provider.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/release-lib.sh"
app=${1:-"$ROOT/build/$FH_APP_NAME.app"}
resources="$app/Contents/Resources"
bin="$app/Contents/MacOS/freehand"
if [[ -e "$resources/freehand/freehand" ]]; then bin="$resources/freehand/freehand"; fi
plutil -lint -s "$app/Contents/Info.plist"
codesign --verify --deep --strict "$app"
cmp "$ROOT/LICENSE" "$resources/LICENSE.freehand"
cmp "$ROOT/THIRD_PARTY_NOTICES.md" "$resources/THIRD_PARTY_NOTICES.md"
cmp "$ROOT/assets/licenses/latex-rust.txt" "$resources/latex-rust.txt"
cmp "$ROOT/assets/licenses/syntax.txt" "$resources/syntax.txt"
version="$(fh_version "$ROOT/Cargo.toml")"
[[ -n "$version" && "$("$bin" --version)" == "freehand $version" ]] || fh_die "unexpected bundled CLI version"
fh_say "Verified $app ($version)"
