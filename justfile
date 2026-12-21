set shell := ["bash", "scripts/dev-shell.sh", "-uc"]
set script-interpreter := ["bash", "scripts/dev-shell.sh"]

default:
    @just --list

# Launch the checkout with bundled plugins; optionally open a repository: `just dev ~/dev/project`.
[positional-arguments]
dev *args:
    PROOFREAD_BUNDLED_PLUGINS="{{ justfile_directory() }}/plugins" cargo run --locked -p proofread-app -- --new-window "$@"

# Build all workspace crates using the development profile.
build:
    cargo build --locked --workspace

# Format all Rust workspace sources in place.
fmt:
    cargo fmt --all

# Check Rust formatting, lint all workspace targets, hold the crate boundaries and evaluate the Home Manager module.
[script]
check:
    set -uo pipefail
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT

    names=()
    pids=()
    run_job() {
        local name="$1"
        shift
        names+=("$name")
        "$@" >"$tmp/$name.log" 2>&1 &
        pids+=("$!")
    }

    run_job boundaries bash -c 'python3 scripts/check-crate-boundaries.py --self-test && python3 scripts/check-crate-boundaries.py'
    run_job house-lints bash -c 'python3 scripts/check-house-lints.py --self-test && python3 scripts/check-house-lints.py'
    run_job spelling typos
    run_job unused-dependencies cargo machete
    run_job home-manager-module nix eval --extra-experimental-features 'nix-command flakes' --impure --raw --file nix/check-home-manager.nix
    run_job nixos-module nix eval --extra-experimental-features 'nix-command flakes' --impure --raw --file nix/check-nixos.nix
    run_job fmt cargo fmt --all -- --check
    run_job clippy cargo clippy --locked --workspace --all-targets -- -D warnings

    status=0
    for i in "${!pids[@]}"; do
        if ! wait "${pids[$i]}"; then
            status=1
            echo "=== FAIL: ${names[$i]} ===" >&2
            cat "$tmp/${names[$i]}.log" >&2
        fi
    done
    exit "$status"

# Reject forbidden transitive normal crate edges, and check the guard itself.
[script]
boundaries:
    set -e
    python3 scripts/check-crate-boundaries.py --self-test
    python3 scripts/check-crate-boundaries.py

# Reject interface code that breaks a house rule (scripts/house-lints.toml), and check the script itself.
[script]
house-lints:
    set -e
    python3 scripts/check-house-lints.py --self-test
    python3 scripts/check-house-lints.py

# Reject misspellings in tracked text (typos; add exceptions in a _typos.toml if one is ever needed).
spelling:
    typos

# Reject dependencies no crate uses (cargo-machete; exceptions live in each manifest's [package.metadata.cargo-machete]).
unused-dependencies:
    cargo machete

# Evaluate the Home Manager module with stand-ins for Home Manager, and hold it to the managed.json the Rust tests read. Builds nothing.
home-manager-module:
    nix eval --extra-experimental-features 'nix-command flakes' --impure --raw --file nix/check-home-manager.nix

# Evaluate the NixOS module with stand-ins for NixOS. Builds nothing.
nixos-module:
    nix eval --extra-experimental-features 'nix-command flakes' --impure --raw --file nix/check-nixos.nix

# Run the workspace tests through nextest, then the doctests (skipped when no crate has any). Filters select nextest tests only, for example `just test navigation:: coverage::`; doctests always run when present.
[positional-arguments]
[script]
test *filters:
    trap 'scripts/dev-recipes.py warn --force' EXIT
    set -e
    cargo nextest run --locked --workspace --no-fail-fast "$@"
    doc_scope="$(scripts/dev-recipes.py doc-scope --workspace)"
    if [ -n "$doc_scope" ]; then
        # shellcheck disable=SC2086
        cargo test --locked $doc_scope --doc
    fi

# Check, then test, one gate at a time on this machine: a second gate waits and names the first, and `kill <pid>` from that line stops it and everything it started.
gate:
    scripts/gate.sh 'just check' 'just test'

# Test one crate: `just t proofread-theme [filter...]`. The small crates that link GPUI pair with `-p proofread-extensions -p proofread-git` to match the workspace feature set without rebuilding `gpui` or compiling `proofread`; every other crate uses `-p`. A crate with no tests passes (a filter that matches nothing does not), and doctests are skipped when the crate has none.
[positional-arguments]
[script]
t crate *filters:
    trap 'scripts/dev-recipes.py warn' EXIT
    set -e
    crate="$1"
    shift
    scope="$(scripts/dev-recipes.py scope "$crate")"
    doc_scope="$(scripts/dev-recipes.py doc-scope "$crate")"
    # A crate with no tests passes; a filter that matches nothing still fails.
    no_tests=()
    if [ "$#" -eq 0 ]; then
        no_tests=(--no-tests pass)
    fi
    if [ "$scope" = small ]; then
        cargo nextest run --locked -p "$crate" -p proofread-extensions -p proofread-git --no-fail-fast "${no_tests[@]}" -E "package(=$crate)" "$@"
    else
        cargo nextest run --locked -p "$crate" --no-fail-fast "${no_tests[@]}" "$@"
    fi
    # Empty when the crate has no library target or no Rust doctests.
    if [ -n "$doc_scope" ]; then
        # shellcheck disable=SC2086
        cargo test --locked $doc_scope --doc
    fi

# Run one module of the `proofread` integration tests, compiling only its domain binary: `just ui-test coverage`.
[script]
ui-test module:
    trap 'scripts/dev-recipes.py warn' EXIT
    set -e
    case "{{ module }}" in
        ''|*[!a-z0-9_]*) echo "ui-test: not a module name: {{ module }}" >&2; exit 2 ;;
    esac
    target="$(scripts/dev-recipes.py test-target "{{ module }}")"
    cargo nextest run --locked -p proofread --test "$target" --no-fail-fast -E "test(/^{{ module }}::/)"

# Clean the workspace's own crates and keep the compiled dependencies.
prune:
    scripts/dev-recipes.py prune

# Start a development session: this checkout's app, built with the Kit's driver, in a private headless sway on Linux or a private background driver with offscreen screenshots on macOS, without reaching your desktop by default. On Linux `just ui-start sample` opens the built-in sample review; `just ui-start branch` restores into a generated branch review; `just ui-start pr` opens pull request 12 from the stand-in GitHub on 127.0.0.1, with its made-up token as the account (never a real one). `just ui-start remote` opens a generated repository as `ssh://localhost/<path>`, through this checkout's helper and a stand-in for ssh (scripts/ssh-loopback.sh). `just ui-start remote-install` is `remote` with the static helper from `nix build .#proofread-remote`, which the app installs into the session's empty home first. On macOS only `sample` is supported and the other scenario names fail as unsupported; the app stays in the background by default, and `PROOFREAD_UI_FOREGROUND=1` lets it show its window. One session per checkout; it builds the app first.
[no-exit-message]
[positional-arguments]
ui-start scenario:
    @scripts/ui-session.sh start "$1"

# Send one driver command to the session and print its JSON reply, for example `just ui find label:Commands`, `just ui click label:Commands`, `just ui type hello`, `just ui resize 900 600`, `just ui appearance dark`. An argument with spaces is quoted for the driver. Works the same on Linux and macOS.
[no-exit-message]
[positional-arguments]
ui +command:
    @scripts/ui-session.sh cmd "$@"

# Take a picture of the session's app window: `just ui-shot palette.png` (relative to where you run it). Uses grim on Linux and the driver's offscreen screenshot on macOS.
[no-exit-message]
[positional-arguments]
ui-shot file:
    @cd {{ quote(invocation_directory()) }} && {{ quote(justfile_directory()) }}/scripts/ui-session.sh shot "$1"

# Stop the session: on Linux the app and its sway, on macOS only the recorded app, by the process ids it recorded. Also clears a session whose processes died.
[no-exit-message]
ui-stop:
    @scripts/ui-session.sh stop
