#!/usr/bin/env bash
# Run a just recipe in the pinned shell, retaining its arguments and working directory.
set -euo pipefail

if [[ -n "${IN_NIX_SHELL:-}" ]]; then
    exec bash "$@"
fi

# The pinned shell is Linux-only. macOS uses the Rust tools on PATH.
if [[ "$(uname -s)" == "Darwin" ]]; then
    exec bash "$@"
fi

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec nix develop "$root" -c bash "$@"
