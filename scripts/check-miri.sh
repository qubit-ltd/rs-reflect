#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"

cd "${repo_root}"
toolchain=$(python3 -c 'import tomllib; from pathlib import Path; print(tomllib.loads(Path(".infra/tools/defaults.toml").read_text())["nightly_toolchain"])')
cargo "+${toolchain}" miri test --locked --no-default-features --test borrowed_value_mode_boundary_tests
