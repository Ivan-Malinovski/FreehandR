#!/usr/bin/env bash
# Run from a fresh directory on Linux x86-64. Accept pre-downloaded files for offline staging.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
[[ $(uname -sm) == 'Linux x86_64' ]]
archive=freehandr-0.1.5-r1-linux-x86_64.tar.gz
wheel=freehand_ai-0.1.5-py3-none-any.whl
if [[ ! -f $archive ]]; then
    curl -fLsS "https://github.com/Xanawer/FreehandR-releases/releases/download/v0.1.5-r1/$archive" -o "$archive"
fi
if [[ ! -f $wheel ]]; then
    python3 -m pip download --only-binary=:all: --no-deps freehand-ai==0.1.5
fi
sha256sum -c <<SUMS
eeffd27fd97990b1e8f50cff4d4c0381d548804a6231db7523da91c0276edefd  $archive
11a1023f73d8fad74734b9d394146d7d37f535961f4dca448632d537637ca06a  $wheel
SUMS
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xzf "$archive" --strip-components=1 -C "$work"
python3 -m venv --without-pip "$work/venv"
constraints=()
if [[ -f $here/dependencies.txt ]]; then constraints=(-c "$here/dependencies.txt"); fi
python3 -m pip --python "$work/venv/bin/python" install -q --disable-pip-version-check "${constraints[@]}" "$wheel"
mkdir results
python3 -m pip --python "$work/venv/bin/python" list --format=freeze --disable-pip-version-check | grep -viE '^(pip|setuptools|freehand-ai)==' > results/dependencies.txt
cc -O2 -Wall "$here/measure.c" -o "$work/measure"
python3 -u "$here/cli.py" "$work"
