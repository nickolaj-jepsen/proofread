default:
    @just --list

# Check Rust formatting, lint all workspace targets and hold the crate boundaries.
check: boundaries
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings

# Reject forbidden transitive normal crate edges, and check the guard itself.
boundaries:
    python3 scripts/check-crate-boundaries.py --self-test
    python3 scripts/check-crate-boundaries.py

# Run the workspace tests through nextest, then the doctests, which nextest cannot run. Filters select nextest tests only, for example `just test navigation:: coverage::`; the doctests always run.
[positional-arguments]
test *filters:
    cargo nextest run --locked --workspace --no-fail-fast "$@"
    cargo test --locked --workspace --doc

# Check, then test, one gate at a time on this machine: a second gate waits and names the first, and `kill <pid>` from that line stops it and everything it started.
gate:
    scripts/gate.sh 'just check' 'just test'
