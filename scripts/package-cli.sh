#!/bin/bash
# Build the Linux CLI, including its terminal, ACP and local web interfaces.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
# shellcheck source=release-lib.sh
. scripts/release-lib.sh
[[ "$(uname -s)-$(uname -m)" == Linux-x86_64 ]] || fh_die "expected a Linux x86_64 build host"
version="$(fh_version Cargo.toml)"
name="freehandr-$version-linux-x86_64"
cargo build --locked --release --no-default-features
mkdir -p dist
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
install -m 755 target/release/freehand "$stage/$name/freehandr"
cp LICENSE THIRD_PARTY_NOTICES.md assets/licenses/syntax.txt "$stage/$name/"
[[ "$("$stage/$name/freehandr" --version)" == "freehand $version" ]] || fh_die "unexpected CLI version"
tar -C "$stage" -czf "dist/$name.tar.gz" "$name"
