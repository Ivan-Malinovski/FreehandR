#!/bin/bash
# Package the two already built apps for this Mac. Leave the signed release and Homebrew workflow alone.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/release-lib.sh"
[[ $# == 0 ]] || fh_die "usage: scripts/local-dmg.sh"
[[ "$(uname -s)" == Darwin ]] || fh_die "a local disk image requires macOS"

arch="$(uname -m)"
case "$arch" in
    arm64) platform=mac-arm64 ;;
    x86_64) platform=mac ;;
    *) fh_die "unexpected Mac architecture: $arch" ;;
esac
version="$(fh_version "$ROOT/Cargo.toml")"
image="freehand-rust-$version-local-$arch.dmg"
native="$FH_APP_NAME.app"
workbench="Freehand Workbench.app"
shell="$ROOT/build/workbench/$platform/$workbench"
[[ -d "$ROOT/build/$native" ]] || fh_die "run scripts/build-app.sh first"
[[ -d "$shell" ]] || fh_die "build the workbench first (see docs/desktop.md)"

out="$ROOT/dist"
mkdir -p "$out"
stage="$(mktemp -d "$out/.local-dmg.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/apps"
ditto "$ROOT/build/$native" "$stage/apps/$native"
ditto "$shell" "$stage/apps/$workbench"
for app in "$native" "$workbench"; do
    "$ROOT/scripts/check-app.sh" "$stage/apps/$app"
done

# Signing changes the bytes in each copy. The linker UUID still identifies the Rust executable.
build_id() {
    dwarfdump --uuid "$1" | awk -v arch="($arch)" '$1 == "UUID:" && $3 == arch { print $2 }'
}
cli="$(build_id "$stage/apps/$native/Contents/MacOS/freehand")"
bundled="$(build_id "$stage/apps/$workbench/Contents/Resources/freehand/freehand")"
[[ -n "$cli" && "$cli" == "$bundled" ]] || fh_die "the apps contain different Rust builds or do not support $arch"

ln -s /Applications "$stage/apps/Applications"
hdiutil create -quiet -volname "$FH_APP_NAME $version local" -srcfolder "$stage/apps" \
    -fs HFS+ -format UDZO "$stage/$image"
hdiutil verify -quiet "$stage/$image"
(cd "$stage" && shasum -a 256 "$image" > "$image.sha256")
mv -f "$stage/$image" "$stage/$image.sha256" "$out/"
fh_say "Verified $out/$image"
