#!/usr/bin/env bash
# Compare this port with the Python Freehand on a copy of a real Freehand home. Both programs print
# `sessions list --all`, and `sessions export` and `trace --verify` for every session, and each pair
# of outputs must be the same bytes.
#
#   FREEHAND_PY_BIN=../FreeHand/.venv/bin/freehand scripts/parity.sh [home to copy, default ~/.freehand]
#
# Each program runs on a fresh copy of one snapshot at the same path, so a session that another
# Freehand writes meanwhile can't make them differ. The snapshot leaves out auth.json. The outputs
# stay in a private temporary directory, named at the end. Exit status 1: at least one output differs.
set -u
home=${1:-${FREEHAND_HOME:-$HOME/.freehand}}
py=${FREEHAND_PY_BIN:-${FREEHAND_PY:+$FREEHAND_PY/.venv/bin/freehand}}
rs=${FREEHAND_RS_BIN:-$(cd "$(dirname "$0")/.." && pwd)/target/release/freehand}
[ -x "$py" ] || { echo "set FREEHAND_PY_BIN to the Python freehand (or FREEHAND_PY to its checkout)" >&2; exit 2; }
[ -x "$rs" ] || { echo "run cargo build --release first (or set FREEHAND_RS_BIN)" >&2; exit 2; }
tmp=${TMPDIR:-/tmp}
out=$(mktemp -d "${tmp%/}/fh-parity.XXXXXX") || exit 2
chmod 700 "$out"
rsync -a --exclude auth.json --exclude auth.lock "$home/" "$out/snapshot/" || exit 2
ids=$(cd "$out/snapshot/sessions" 2>/dev/null && ls -d -- */ 2>/dev/null | tr -d /)

run() { # run <program> <args>...: what it prints, then its exit status
    (cd "$out/run" && HOME="$out/run" FREEHAND_HOME="$out/run/home" NO_COLOR=1 TERM=dumb COLUMNS=200 \
        perl -e 'alarm 120; exec @ARGV' "$@" </dev/null 2>&1; echo "[exit $?]")
}

for side in py rs; do
    bin=$py; [ "$side" = rs ] && bin=$rs
    rm -rf "$out/run" && mkdir -p "$out/run" "$out/$side/export" "$out/$side/verify"
    cp -cR "$out/snapshot" "$out/run/home" 2>/dev/null || cp -R "$out/snapshot" "$out/run/home"
    run "$bin" sessions list --all > "$out/$side/list.txt"
    for id in $ids; do
        run "$bin" sessions export "$id" > "$out/$side/export/$id.md"
        run "$bin" trace --verify "$id" > "$out/$side/verify/$id.txt"
    done
done
rm -rf "$out/run" "$out/snapshot"

status=0
n=$(echo $ids | wc -w | tr -d ' ')
if cmp -s "$out/py/list.txt" "$out/rs/list.txt"; then echo "sessions list --all: same"
else echo "sessions list --all: differs"; status=1; fi
for kind in export verify; do
    same=0 differ=
    for f in "$out/py/$kind"/*; do
        if cmp -s "$f" "$out/rs/$kind/${f##*/}"; then same=$((same + 1)); else differ="$differ ${f##*/}"; fi
    done
    echo "$kind: $same of $n the same${differ:+; differ:$differ}"
    [ -n "$differ" ] && status=1
done
echo "outputs: $out/py and $out/rs (remove the directory when done)"
exit $status
