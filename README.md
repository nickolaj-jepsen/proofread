# Proofread

Proofread is a native Linux desktop app for reviewing local Git changes. Its Rust workspace includes the GPUI interface, Git adapter, review model, diff tools, and extension host.

## Develop

On x86-64 or AArch64 Linux, install Nix with flakes and the `nix-command` feature enabled. From the checkout:

```sh
nix develop
cargo run --locked -p proofread-app
```

Launching the window needs a graphical session. The development shell supplies Rust, just, and the native build and runtime libraries.

## Verify

Run the same commands as CI from the checkout (or just the recipes if already in the shell):

```sh
nix develop -c just check  # Rust formatting and Clippy, including test targets
nix develop -c just test   # workspace tests
```

For a shorter edit loop, select the relevant Cargo target; for example:

```sh
nix develop -c cargo test --locked -p proofread --test navigation
```

Before a release, run `nix build` to build the wrapped desktop package. The GitHub Actions workflow also runs this on `v*` tags and manual dispatch. See [AGENTS.md](AGENTS.md) for the change-to-test map.
