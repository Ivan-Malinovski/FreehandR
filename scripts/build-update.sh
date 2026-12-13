#!/bin/bash
# Build all requested replacements before the running CLI swaps any of them into place.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/release-lib.sh

scripts/build-app.sh
for component in "$@"; do
    case "$component" in
        workbench)
            (cd desktop && npm ci --no-audit --no-fund && npm run app)
            platform=mac
            if [[ "$(uname -m)" == arm64 ]]; then platform=mac-arm64; fi
            app="build/workbench/$platform/Freehand Workbench.app"
            scripts/check-app.sh "$app"
            mv "$app" "build/Freehand Workbench.app"
            ;;
        t3)
            # The native build also serves ACP. Keep the provider's launcher and private profile as-is.
            help="$(target/release/freehand acp --help)"
            [[ "$help" == *--t3-codex* ]] || fh_die "this commit does not support the T3 Code provider"
            install -m 700 target/release/freehand build/freehand-t3
            ;;
        *) fh_die "unknown update component: $component" ;;
    esac
done
