#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"

cd "${repo_root}"

# Cargo prefers CARGO_ENCODED_RUSTFLAGS when both variables are set. Preserve
# whichever input Cargo will consume and append the required strategy last.
if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    CARGO_ENCODED_RUSTFLAGS+=$'\x1f-C\x1fpanic=abort'
    export CARGO_ENCODED_RUSTFLAGS
    printf 'Running panic-abort fixture with CARGO_ENCODED_RUSTFLAGS (panic=abort appended)\n'
else
    export RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }-C panic=abort"
    printf 'Running panic-abort fixture with RUSTFLAGS=%s\n' "${RUSTFLAGS}"
fi
cargo +1.100.1 run --locked -p qubit-reflect --bin panic_abort_invocation_fixture
