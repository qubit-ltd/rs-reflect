#!/usr/bin/env bash
set -euo pipefail

cargo_bin=$(command -v cargo) || {
    echo "error: cargo is not available on PATH" >&2
    exit 127
}
if [[ -n ${RS_REFLECT_CARGO_TARGET_DIR:-} ]]; then
    export CARGO_TARGET_DIR=$RS_REFLECT_CARGO_TARGET_DIR
else
    target_dir=${CARGO_TARGET_DIR:-}
    if [[ "$target_dir" == */tests/trybuild || "$target_dir" == */tests/trybuild/ ]]; then
        export CARGO_TARGET_DIR=${target_dir%/}
        export CARGO_TARGET_DIR=${CARGO_TARGET_DIR%/tests/trybuild}
    fi
fi
exec "$cargo_bin" "$@"
