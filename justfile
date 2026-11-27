default:
    @just --list

# Check Rust formatting and lint all workspace targets.
check:
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings

# Run all workspace tests, including integration tests and doctests.
test:
    cargo test --locked --workspace
