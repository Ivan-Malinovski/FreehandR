#!/bin/bash
# Finalize only the selected assets. Called from Actions or scripts/publish.sh after signing and testing.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=release-lib.sh
. "$ROOT/scripts/release-lib.sh"
mode="${1:-}"
platforms="${2:-}"
version="$(fh_version "$ROOT/Cargo.toml")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-r[1-9][0-9]*)?$ ]] || fh_die "invalid release version"
tag="v$version"
cd "$ROOT/dist"
linux="freehandr-$version-linux-x86_64.tar.gz"
mac="freehand-rust-$version.dmg"
case "$platforms" in
    linux) files=("$linux") ;;
    macos) files=("$mac") ;;
    both) files=("$linux" "$mac") ;;
    *) fh_die "expected linux, macos or both" ;;
esac
for file in "${files[@]}"; do
    [[ -s "$file" && ! -L "$file" ]] || fh_die "missing release asset: $file"
done
shasum -a 256 "${files[@]}" > SHA256SUMS
shasum -a 256 -c SHA256SUMS
# Keep Markdown backticks and the installer’s $HOME literal in the release notes.
# shellcheck disable=SC2016
{
    if [[ -n "${FH_RELEASE_NOTES:-}" ]]; then printf '%s\n\n' "$FH_RELEASE_NOTES"; fi
    if [[ "$platforms" != linux ]]; then
        printf '**macOS 13+, Apple Silicon** — Download `%s` and `SHA256SUMS`.\n\n' "$mac"
        printf 'Run `shasum -a 256 --ignore-missing -c SHA256SUMS` in the download folder. '
        printf 'After verification, open the DMG and drag FreehandR to Applications.\n\n'
    fi
    if [[ "$platforms" != macos ]]; then
        printf '**Linux x86-64 (glibc 2.35+)** — Download `%s` and `SHA256SUMS`, then:\n\n' "$linux"
        printf '```sh\nsha256sum --ignore-missing -c SHA256SUMS &&\n  tar -xzf %s &&\n' "$linux"
        printf '  install -Dm755 %s/freehandr "$HOME/.local/bin/freehandr"\n```\n\n' "${linux%.tar.gz}"
    fi
    printf 'Compare the SHA-256 of your download to `SHA256SUMS`. Only run FreehandR in trusted projects.\n'
} > release-notes.md

case "$mode" in
    preview) exit 0 ;;
    repository)
        repo="$FH_GH_REPO"
        target="$(git -C "$ROOT" rev-parse HEAD)"
        [[ "$(gh api "repos/$repo/commits/main" --jq .sha)" == "$target" ]] || fh_die "main changed; rebuild"
        ;;
    public-downloads)
        # Target a commit in the downloads repo, never push the private source or its tags there.
        repo="${FH_DOWNLOADS_REPO:-}"
        [[ "$repo" =~ ^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$ ]] || fh_die "set FH_DOWNLOADS_REPO to owner/repo"
        [[ "${repo%/*}" == "${FH_GH_REPO%/*}" && "$repo" != "$FH_GH_REPO" ]] || fh_die "use a separate downloads repo"
        [[ "$(gh api "repos/$repo" --jq .visibility)" == public ]] || fh_die "expected a public downloads repo"
        target="$(gh api "repos/$repo/commits/HEAD" --jq .sha)"
        ;;
    *) fh_die "expected preview, repository or public-downloads" ;;
esac
[[ "$target" =~ ^[a-f0-9]{40}$ ]] || fh_die "expected an initialized GitHub repository"
refs="$(gh api "repos/$repo/git/matching-refs/tags/$tag" --jq '.[].ref')"
if grep -Fxq "refs/tags/$tag" <<< "$refs" || gh release view "$tag" -R "$repo" >/dev/null 2>&1; then
    fh_die "$tag already exists in $repo; never replace a published version"
fi
files+=(SHA256SUMS)
gh release create "$tag" -R "$repo" --draft --target "$target" --title "$FH_APP_NAME $version" \
    --notes-file release-notes.md "${files[@]}"
# Compare the actual bytes received by GitHub, including the manifest, before making anything visible.
expected="$(shasum -a 256 "${files[@]}" | LC_ALL=C sort)"
received="$(gh release view "$tag" -R "$repo" --json isDraft,assets --jq '
    select(.isDraft) | .assets[] | select(.state == "uploaded") |
    (.digest | ltrimstr("sha256:")) + "  " + .name' | LC_ALL=C sort)"
[[ "$received" == "$expected" ]] || fh_die "upload verification failed; inspect the draft $tag"
gh release edit "$tag" -R "$repo" --draft=false --latest
fh_say "Published https://github.com/$repo/releases/tag/$tag"
