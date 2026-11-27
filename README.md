# Proofread

Proofread is a native Linux desktop app for reviewing local Git changes. Its Rust workspace includes the GPUI interface, Git adapter, review model, diff tools, and extension host.

## Develop

On x86-64 or AArch64 Linux, install Nix with flakes and the `nix-command` feature enabled. From the checkout:

```sh
nix develop
cargo run --locked -p proofread-app
```

Launching the window needs a graphical session. The development shell supplies Rust, just, and the native build and runtime libraries.

First-party plugins live under `plugins/` and are bundled with the installed app. A development run has no bundled directory unless you name it, so to try **Open pull request** (Ctrl-Shift-P) point the app at the checkout's plugins:

```sh
PROOFREAD_BUNDLED_PLUGINS="$PWD/plugins" cargo run --locked -p proofread-app
```

Proofread, not the GitHub plugin, keeps the access token you connect for a private pull request (a file under the app's data directory, readable only by you), and sends it only to the GitHub API address. Set `PROOFREAD_GITHUB_API_URL` to use another endpoint, such as a GitHub Enterprise server or a local test server.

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
