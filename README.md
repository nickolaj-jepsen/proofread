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

## Read a branch review

**Compare…** (Ctrl-Shift-D) reviews a feature branch against a target without checking either out; **Open pull request** reads a GitHub pull request in the same reader. The changed files are the navigator and the selected file's diff is the working view. In a window too narrow to keep the list beside a diff of useful width, the list gives up its column and the same files are one command away.

| Keys | Action |
| --- | --- |
| Up, Down, Home, End | Choose a file in the list; the diff follows |
| `[` `]` / `p` `n` | Previous or next file / change, from the list or the diff. A change is one run of added or removed lines; at a file's last (first) change, `n` (`p`) moves to the next (previous) file and says so |
| Enter / Esc | List to diff / diff back to the list (the file picker when the list has no column) |
| Up, Down, PgUp, PgDn, Home, End | Scroll the diff once Enter has handed it the keyboard; Shift-Up and Shift-Down select lines. Long lines wrap, so nothing is cut off sideways |
| `?` | Show or hide the keys on screen in a window too narrow to keep them there (they are always shown at laptop width) |
| Ctrl-G | Go to a changed file by name |
| Ctrl-Shift-H | Show or hide the feature's commits, or the pull request's description |
| Ctrl-Shift-T | Switch between the merge base and tip to tip |

## Write private findings

In a branch review or a pull request you can write findings that stay on this device: about a line, a file (including a rename, a binary file or one too large to show), or the whole comparison. A finding may be a question, a note or a defect. Writing, editing or removing one sends nothing and marks nothing reviewed. The draft is saved as you work, one file per review, under `drafts/` beside the workspace state file (`${XDG_STATE_HOME:-~/.local/state}/proofread/`), and an unreadable draft file is treated as an empty draft. The review you were reading comes back on the next start, at the same revisions, mode, file and change, even after a crash: its place is written to `workspace.json` as you read, and a branch or pull request that moved on while the application was closed is still read at the revisions you pinned. A review that cannot be reopened (the repository is gone, a revision was removed, the pull request cannot be fetched) is named with the reason and a retry, and its findings stay readable. Closing never asks you to publish or discard a draft; only a finding you are still typing, and have not saved, holds the close back.

| Keys | Action |
| --- | --- |
| Ctrl-Alt-L | Write on the selected line. With no line selected it selects the first line of the current change (`p` `n` choose the change); Shift-Up and Shift-Down move the selection, and a run of lines is written on its last line. Clicking a line number, or the diff's add control beside a line, chooses either side |
| Ctrl-Alt-F | Write on the file the diff shows |
| Ctrl-Alt-C | Write on the whole comparison |
| Ctrl-Alt-D | Show or hide the private draft, which lists every finding with the revisions and line text it was written against, and leads to each; Esc closes it |
| Ctrl-Enter / Esc | Save / cancel in the finding editor |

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
