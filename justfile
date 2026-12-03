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

# Run all workspace tests, including integration tests and doctests.
test:
    cargo test --locked --workspace
