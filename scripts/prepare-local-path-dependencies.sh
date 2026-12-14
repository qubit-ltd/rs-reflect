#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
config="$project_root/.infra/ci/local-path-dependencies.tsv"
[[ -f "$config" ]] || { echo "error: dependency snapshot is missing: $config" >&2; exit 1; }

while IFS=$'\t' read -r relative_path repository_url revision; do
    [[ -z "$relative_path" || "$relative_path" == \#* ]] && continue
    [[ "$relative_path" == ../* && "$relative_path" != *$'\t'* ]] || {
        echo "error: invalid local dependency path '$relative_path'" >&2
        exit 1
    }
    [[ -n "$repository_url" && "$revision" =~ ^[0-9a-f]{40}$ ]] || {
        echo "error: expected repository URL and fixed 40-digit revision for '$relative_path'" >&2
        exit 1
    }

    target=$(realpath -m "$project_root/$relative_path")
    [[ "$target" == "$(dirname "$project_root")"/* ]] || {
        echo "error: dependency path escapes the project parent: $relative_path" >&2
        exit 1
    }
    if [[ -e "$target" && ! -e "$target/.git" ]]; then
        echo "error: refusing to replace existing dependency path without Git metadata: $target" >&2
        exit 1
    fi
    if [[ -e "$target/.git" ]]; then
        actual=$(git -C "$target" rev-parse HEAD)
        [[ "$actual" == "$revision" ]] || {
            echo "error: $relative_path is at $actual, expected $revision" >&2
            exit 1
        }
        continue
    fi

    temp=$(mktemp -d "$(dirname "$target")/.rs-atomic-checkout.XXXXXX")
    cleanup() {
        rm -rf -- "$temp"
    }
    trap cleanup EXIT
    git -C "$temp" init --quiet
    git -C "$temp" remote add origin "$repository_url"
    git -C "$temp" fetch --quiet --depth 1 origin "$revision"
    git -C "$temp" checkout --quiet --detach FETCH_HEAD
    actual=$(git -C "$temp" rev-parse HEAD)
    [[ "$actual" == "$revision" ]] || {
        echo "error: fetched $relative_path revision $actual, expected $revision" >&2
        exit 1
    }
    mv -- "$temp" "$target"
    trap - EXIT
done < "$config"
