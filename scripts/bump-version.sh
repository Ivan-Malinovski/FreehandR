#!/bin/bash
# Set the version of the next release of the port.
#
#   scripts/bump-version.sh                         update the Cargo, runtime and desktop versions
#   scripts/bump-version.sh --print                 print the next version, change nothing
#   scripts/bump-version.sh --next <current> <upstream>   print the next version after <current>
#
# The upstream version is __version__ on the Upstream branch. A new upstream version starts again without a
# revision (0.1.4); another release on the same upstream version adds one (0.1.3-r1, 0.1.3-r2). Homebrew upgrades
# a cask only when its version string changes, so every release needs a new one.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=release-lib.sh
. "$ROOT/scripts/release-lib.sh"

next_version() {
    local current="$1" upstream="$2" base rev=0
    base="${current%%-r*}"
    if [[ "$base" != "$upstream" ]]; then
        printf '%s\n' "$upstream"
        return
    fi
    [[ "$current" == *-r* ]] && rev="${current##*-r}"
    [[ "$rev" =~ ^[0-9]+$ ]] || fh_die "cannot read the revision of $current"
    printf '%s-r%d\n' "$upstream" $((10#$rev + 1))
}

mode="write"
case "${1:-}" in
    --next) [[ $# == 3 ]] || fh_die "usage: --next <current> <upstream>"; next_version "$2" "$3"; exit 0 ;;
    --print) mode=print ;;
    "") ;;
    *) fh_die "unknown option $1" ;;
esac

if git -C "$ROOT" show-ref --verify --quiet refs/heads/Upstream; then
    upstream="$(git -C "$ROOT" show refs/heads/Upstream:src/freehand/__init__.py | sed -n 's/^__version__ = "\(.*\)"$/\1/p')"
else
    # A single-branch clone can release a new revision without changing the Python version it tracks.
    upstream="$(sed -n 's/^pub const VERSION: &str = "\(.*\)";$/\1/p' "$ROOT/src/runtime/agent.rs")"
fi
[[ "$upstream" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fh_die "cannot read the upstream version"
current="$(fh_version "$ROOT/Cargo.toml")"
next="$(next_version "$current" "$upstream")"
if [[ $mode == print ]]; then
    printf '%s\n' "$next"
    exit 0
fi

# BSD sed requires a separate empty backup suffix; GNU sed does not accept one.
inplace=(-i)
if [[ "$(uname -s)" == Darwin ]]; then inplace+=(""); fi
sed "${inplace[@]}" -e "/^\[package\]/,/^\[/ s|^version = \".*\"|version = \"$next\"|" "$ROOT/Cargo.toml"
sed "${inplace[@]}" -e "s|^pub const VERSION: &str = \".*\";|pub const VERSION: \&str = \"$upstream\";|" \
    "$ROOT/src/runtime/agent.rs"
[[ "$(fh_version "$ROOT/Cargo.toml")" == "$next" ]] || fh_die "cannot write $next into Cargo.toml"
grep -q "^pub const VERSION: &str = \"$upstream\";" "$ROOT/src/runtime/agent.rs" || fh_die "cannot write agent.rs"
(cd "$ROOT" && cargo metadata --format-version 1 >/dev/null) || fh_die "cannot update Cargo.lock"
# The two root entries in the npm lockfile precede the first dependency. Leave dependency versions alone.
for manifest in "$ROOT"/desktop/package{,-lock}.json; do
    sed "${inplace[@]}" -e "1,/\"devDependencies\"/ s|\"version\": \"[^\"]*\"|\"version\": \"$next\"|" "$manifest"
    grep -Fq "\"version\": \"$next\"" "$manifest" || fh_die "cannot write $next into $manifest"
done
fh_say "Version $current -> $next (upstream $upstream)"
