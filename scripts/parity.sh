#!/usr/bin/env bash
# Compare the output and exit status of sessions list --all, sessions export and trace --verify.
#
#   FREEHAND_PY_BIN=../FreeHand/.venv/bin/freehand scripts/parity.sh [home to copy, default ~/.freehand]
#
# Each side gets a fresh copy of the same session and trace data, at the same path. Only the reports
# remain in the private directory named at the end. Exit status 1 means a difference, 2 a setup error.
set -eu
shopt -s nullglob dotglob
umask 077
home=${1:-${FREEHAND_HOME:-$HOME/.freehand}}
py=${FREEHAND_PY_BIN:-${FREEHAND_PY:+$FREEHAND_PY/.venv/bin/freehand}}
rs=${FREEHAND_RS_BIN:-$(cd "$(dirname "$0")/.." && pwd)/target/release/freehand}
[ -f "$py" ] && [ -x "$py" ] || { echo "set FREEHAND_PY_BIN or FREEHAND_PY to the Python checkout" >&2; exit 2; }
[ -f "$rs" ] && [ -x "$rs" ] || { echo "run cargo build --release first (or set FREEHAND_RS_BIN)" >&2; exit 2; }
[[ $py == /* ]] || py="$PWD/$py"
[[ $rs == /* ]] || rs="$PWD/$rs"
[ -d "$home" ] || { echo "no Freehand home to compare" >&2; exit 2; }
tmp=${TMPDIR:-/tmp}
[[ $tmp == /* ]] || tmp="$PWD/$tmp"
out=$(mktemp -d "${tmp%/}/fh-parity.XXXXXX") || exit 2
trap 'rm -rf "$out/run" "$out/snapshot"' EXIT
mkdir "$out/snapshot"
for part in sessions trace; do
    dir="$home/$part"
    if [ -d "$dir" ] && [ ! -L "$dir" ]; then
        # Recursive copy without links, devices or sockets. Other state (including sign-ins) stays outside.
        rsync -rt --exclude auth.json --exclude auth.lock "$dir/" "$out/snapshot/$part/" || exit 2
    fi
done

run() {
    local rc=0
    (cd "$out/run" && HOME="$out/run" FREEHAND_HOME="$out/run/home" NO_COLOR=1 TERM=dumb COLUMNS=200 \
        perl -e 'alarm 120; exec @ARGV' "$@" </dev/null 2>&1) || rc=$?
    echo "[exit $rc]"
}

# --all covers working directories. Both CLIs would still truncate the list at 30 rows by default.
sessions=("$out/snapshot/sessions"/*/)
n=${#sessions[@]}
for side in py rs; do
    bin=$py; [ "$side" = rs ] && bin=$rs
    mkdir -p "$out/run" "$out/$side/export" "$out/$side/verify"
    if ! cp -cR "$out/snapshot" "$out/run/home" 2>/dev/null; then
        rm -rf "$out/run/home"
        cp -R "$out/snapshot" "$out/run/home" || exit 2
    fi
    run "$bin" sessions list --all --limit "$n" > "$out/$side/list.txt"
    for dir in "$out/snapshot/sessions"/*; do
        [ -d "$dir" ] || continue
        id=${dir##*/}
        run "$bin" sessions export -- "$id" > "$out/$side/export/$id.md"
        run "$bin" trace --verify -- "$id" > "$out/$side/verify/$id.txt"
    done
    rm -rf "$out/run"
done

status=0
if cmp -s "$out/py/list.txt" "$out/rs/list.txt"; then echo "sessions list --all: same"
else echo "sessions list --all: differs"; status=1; fi
for kind in export verify; do
    same=0 differ=
    for f in "$out/py/$kind"/*; do
        if cmp -s "$f" "$out/rs/$kind/${f##*/}"; then same=$((same + 1)); else differ="$differ ${f##*/}"; fi
    done
    echo "$kind: $same of $n the same${differ:+; differ:$differ}"
    [ -z "$differ" ] || status=1
done
echo "outputs: $out/py and $out/rs (remove the directory when done)"
exit $status
