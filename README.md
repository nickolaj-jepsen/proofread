# Proofread

Proofread is a native desktop app for reviewing local Git changes and GitHub pull requests. Findings stay private on this device until you send them to GitHub or hand them to an agent.

## Run it

On Linux (x86-64 or AArch64) or macOS, with Nix (flakes and `nix-command` enabled), from the checkout:

```sh
nix run .#dev                  # the checkout, in the pinned shell, with the plugins under plugins/
nix run .                      # the wrapped release package
nix run . -- ~/dev/project     # open a repository
```

Inside `nix develop`, `just dev [repository]` launches the checkout the same way.

On macOS the package holds `Applications/Proofread.app`, and its `bin/proofread` runs the program in that app. It has no remote helper, which is built on Linux: to open repositories on a remote host, set `PROOFREAD_REMOTE_HELPER` to the `proofread-remote` of a Linux build.

Without Nix, on macOS and Windows, with Rust 1.100 and a C compiler (Xcode's tools, or the Visual Studio build tools), from the checkout:

```sh
PROOFREAD_BUNDLED_PLUGINS="$PWD/plugins" cargo run --locked -p proofread-app
```

In PowerShell, set it first: `$env:PROOFREAD_BUNDLED_PLUGINS = "$PWD\plugins"`.

On macOS, `just ui-start sample` drives the app in the background and saves offscreen screenshots; set `PROOFREAD_UI_FOREGROUND=1` to watch it instead. The other UI session scenarios are Linux-only.

A release has an archive for Linux (x86-64 and AArch64), `Proofread.app` for macOS on Apple silicon, and a folder for 64-bit Windows whose `bin\proofread.exe` is the program. The macOS and Windows releases are not signed with a Developer ID or notarized.

- macOS refuses to open `Proofread.app` until you run `xattr -dr com.apple.quarantine Proofread.app`; Windows asks under **More info** whether to run it anyway.
- On Windows a release build opens no console, so what it says of a wrong command line is not shown in a terminal.

`proofread <repository>` opens a folder, `proofread .` the current one. A repository on another machine is `ssh://<host>/<absolute path>` or `<host>:/<absolute path>`; the second form is remote only when no local path has that name. On Windows one letter before the colon is a drive: write such a host as `ssh://`.

While Proofread runs, the command opens the repository in its window and ends. `--new-window` starts another Proofread instead.

| Variable | Effect |
| --- | --- |
| `PROOFREAD_GITHUB_API_URL` | The GitHub API address, for GitHub Enterprise or a local test server |
| `PROOFREAD_GITHUB_SIGN_IN_URL` | The origin of GitHub's sign-in page, for GitHub Enterprise or a local test server. Without it, setting `PROOFREAD_GITHUB_API_URL` hides "Sign in on GitHub…" |
| `PROOFREAD_BUNDLED_PLUGINS` | The directory of plugins that load at startup without approval. The package sets it; a bare `cargo run` has none |
| `PROOFREAD_REMOTE_HELPER` | The `proofread-remote` executable to install on remote hosts. The package sets it on x86_64 Linux |

## Where your files are kept

| Platform | State directory | Data directory | Config directory |
| --- | --- | --- | --- |
| Linux and other Unix | `$XDG_STATE_HOME/proofread`, else `~/.local/state/proofread` | `$XDG_DATA_HOME/proofread`, else `~/.local/share/proofread` | `$XDG_CONFIG_HOME/proofread`, else `~/.config/proofread` |
| macOS | `~/Library/Application Support/proofread/state` | `~/Library/Application Support/proofread/data` | `~/Library/Application Support/proofread/config` |
| Windows | `%LOCALAPPDATA%\proofread\state` (else `%APPDATA%`, else `%USERPROFILE%\AppData\Local`) | `...\proofread\data` | `...\proofread\config` |

An absolute `XDG_STATE_HOME`, `XDG_DATA_HOME` or `XDG_CONFIG_HOME` is honoured on every platform; a relative or empty one is ignored. If no directory can be determined, nothing is written and connecting an account is refused. The macOS and Windows rules are tested but have never been run on those systems.

In the state directory:

| File | Holds |
| --- | --- |
| `workspace.json` | Recent repositories and layout, the open review and your place in it |
| `drafts/<digest>.json` | A review's findings and its plugin runs (the newest 50) |
| `drafts/<digest>.choices.json` | What you left out of each destination, the summary, unfinished text, what was handed off |
| `drafts/<digest>.replies.json` | Unsent replies, and a reply that was sent with no answer |
| `coverage/<digest>.json` | Reviewed marks, and the holds left by unreviewing a file (at most 1000) |
| `publications/<digest>.json` | Every attempt to send a review to GitHub, at most 100 records and 8 MiB |
| `running.lock`, `running.sock` | The Proofread that runs, and where a later `proofread` command hands it a repository. Not on Windows |
| `reviews/` | One small record per review, which the review picker lists from |

In the data directory:

| File | Holds |
| --- | --- |
| `accounts/<provider id>.token` | Two lines: the origin the account was connected for, then the token. Mode `0600` in a `0700` directory |
| `accounts/<provider id>.json` | What was last known of that account: its name, whether the token was accepted, and the review or repository it was refused for. Never the token |
| `plugins/<name>/` | Plugins you installed. Each needs approval under Plugins in the settings, or its folder in `managed.json`, before any of it runs |
| `plugin-approvals.json` | The plugins you approved, each with its folder, its version and what it asked for. Mode `0600` |
| `code-approvals.json` | The repositories whose code you let language servers read, at most 500, each with its folder or address and its name. Mode `0600` |
| `code-approvals.lock` | Empty. Locked while that file is saved |
| `plugin-secrets/<plugin id>/<key>` | A key or password you entered for a plugin, at most 64 KB. Mode `0600` in a `0700` directory |
| `gpui-shell/plugins/<id>/` | What a plugin saved |

In the config directory:

| File | Holds |
| --- | --- |
| `preferences.json` | Your [preferences](#preferences) |
| `managed.json` | Preferences declared by another tool. Proofread never writes it |

In the `proofread` folder of each repository's Git directory:

| File | Holds |
| --- | --- |
| `snapshots/` | The copies that reviews of uncommitted changes are read from |
| `in-use/<copy>`, `lock` | Empty. A running Proofread locks them so that no other deletes a copy it uses |

In the cache directory, which is `$XDG_CACHE_HOME/proofread`, else `~/.cache/proofread`; `~/Library/Caches/proofread` on macOS and `%LOCALAPPDATA%\proofread\cache` on Windows:

| Folder | Holds |
| --- | --- |
| `trees/` | The revisions that language servers read, each a copy of the files Git has for it. Removed when Proofread quits, or after a crash when a name is next looked up |
| `kept/` | What the servers built from a repository. Removed when it has not been used for 30 days |
| `pulls/<host>/<owner>/<repository>.git` | Commits of pull requests that the repository open here does not have, fetched to look up names in them |

Everything in it can be deleted while no Proofread runs.

Things to know:

- **Back up `workspace.json` before running an older build.** A build that does not recognize a saved field starts with an empty workspace and can overwrite it. Findings and marks are in other files and survive.
- **An unreadable draft is an empty draft. An unreadable publication file is not an empty history:** it is left untouched, and sending from that review is unavailable until you move or repair it. A full history refuses a new attempt; it never drops an old record.
- **Snapshots include untracked files**, such as a forgotten `.env`. Ignore what should not be copied. They stay until you clear old ones under **Files on this device** in the settings. Deleting the folder while no Proofread runs is safe too, but earlier reviews of uncommitted changes can then no longer be opened.
- **Windows has no file modes.** The files given a mode above have the access of your profile folder there, which other accounts cannot read unless you changed that.
- **The token goes only to the origin it was connected for**, over `https` or to this computer's loopback host. A token file with no origin line is never sent: connect the account again.
- **An unreadable `plugin-approvals.json` approves nothing** and is never overwritten. Correct or delete it to approve plugins for longer than until you close Proofread. The same holds for `code-approvals.json` and the repositories in it.
- **Looking up names needs a language server on the machine that has the repository**, one per language: [Preferences](#preferences) lists which. It reads a copy of the revision, never your checkout, in a sandbox where [bubblewrap](https://github.com/containers/bubblewrap) works. Names in a pull request are looked up on this computer, in a sandbox or not at all, and the project's direnv environment is not used for them.
- A revision over 512 MB, or with more than 200,000 files and folders, is not copied, so no name in it is looked up. Files over 8 MB are left out of the copy.
- At most 500 uses of a name are listed, and a file over 512 KiB is not shown beside the list.
- Rust code for another platform, or for a Cargo feature that is off by default, is not read: a list of uses leaves out those in it.
- A changed file over 32 MB, or a repository with no commit, cannot be reviewed as uncommitted changes.

## Preferences

```json
{ "version": 1, "coverage": "manual" }
```

Both files are read when Proofread starts, and again when its window gets the focus or you press **Look again** under Plugins. A key that is missing from a file, or has an unknown value there, is skipped: `managed.json` falls back to `preferences.json`, and that to the default. A file that cannot be read is never overwritten, and its last good values stay in use.

`managed.json` takes the same keys, and `"managed_by"` may name the tool that writes it. Its values win over `preferences.json`. A value changed in Proofread over a managed one, or while `preferences.json` is read-only, lasts until restart, or until the file says something else. What `managed.json` says of whether a plugin runs, or of its folder, counts from the next start.

`coverage`:

- `"manual"` (the default): a file is marked Reviewed only by `r` or its checkbox.
- `"automatic"`: a file is also marked once its end has been on screen and it has scrolled out of the top, unless hidden whitespace hides a change in it.
- `"off"`: no marks, totals or collapsing. Nothing is collected and nothing is erased.

The other keys:

| Key | Values | Default |
| --- | --- | --- |
| `theme` | `"system"`, `"light"`, `"dark"` | `"system"` |
| `interface_size` | 80 to 200, in percent. The zoom keys change it too | 100 |
| `code_font` | The name of an installed font | `"JetBrains Mono"` |
| `code_size` | 80 to 150, in percent of the interface | 100 |
| `wrap_lines` | `true`, `false` | `true` |
| `unchanged_lines` | `3`, `10`, `25`, `"whole_file"` | `3` |
| `generated_files` | A list of [patterns](#generated-files) | None |
| `editor` | `"vscode"`, `"vscodium"`, `"zed"`, `"idea"`, or `"command"` for what `editor_command` says | None. It is not guessed |
| `editor_command` | See [below](#the-editors-command) | None |
| `language_server_rust` | The full path of a rust-analyzer | None. It is looked for on your `PATH` and, but for a pull request, in the project's direnv environment |
| `language_server_typescript` | The full path of a tsc 7, tsgo, vtsls or typescript-language-server | None, as above |
| `language_server_python` | The full path of a ty or zuban | None, as above |
| `language_server_go` | The full path of a gopls | None, as above |
| `check_pull_requests` | `true`, `false` | `true` |
| `finish_on` | `"github"`, `"handoff"` | `"github"` |
| `handoff_format` | The id of a plugin's format | The first one |
| `handoff_folder` | An absolute path, or one that starts with `~` | `"~"` |
| `notify_review_requests` | `true`, `false`. Asks the forge about every 5 minutes | `false` |
| `notify_pull_request` | `true`, `false`. Needs `check_pull_requests` | `false` |
| `notify_branch` | `true`, `false` | `false` |
| `notify_runs` | `true`, `false` | `false` |
| `plugins` | `{ "<plugin id>": { "on": false, "settings": { "<key>": … } } }`. The keys are those its `proofread-plugin.json` declares. A secret is not read from here: enter it on the plugin's page in the settings | On, and what the plugin declares |

At most 5 notifications are sent until the window is used again, and 40 in 24 hours. What happens within 2 seconds is sent as one.

Only `managed.json` can say these of a plugin, beside `on` and `settings`:

| Key | Value |
| --- | --- |
| `folder` | The absolute path the plugin was installed from. The plugin with this id counts as approved while its folder, with every link followed, is this one |
| `secret_files` | `{ "<key>": "<path>" }`, for the secrets it declares. The path is absolute, or starts with `~/`, `${XDG_RUNTIME_DIR}/` or `%r/`, as agenix and sops-nix write it. The file holds at most 64 KB and is not in the Nix store. With a `folder`, only the plugin in it gets them |

With Home Manager, import `homeModules.default` of this flake, and it writes `managed.json` and installs the plugins, in the folders above: on macOS under `~/Library/Application Support/proofread`, unless `xdg.enable` sets the XDG variables. Every setting above is an option:

```nix
programs.proofread = {
  enable = true;
  settings.theme = "dark";
  plugins."dev.example.lint" = {
    source = inputs.lint-plugin;
    secretFiles.api_key = config.age.secrets.lint.path;
  };
};
```

On NixOS, `nixosModules.default` provides `programs.proofread.enable` (and `programs.proofread.package`) to install Proofread system-wide, and `overlays.default` adds `pkgs.proofread` (and `pkgs.proofread-remote` on `x86_64-linux`).

### Generated files

Lock files and other well-known generated names start collapsed: `KNOWN` in `crates/proofread-generated/src/known.rs` lists them. `generated_files` adds to them, and each entry is a pattern in the style of a `.gitignore`:

- `*` stands for any characters but `/`, and `?` for one. `**` between slashes stands for any folders, also none.
- A pattern with a `/` at its start or in it is read from the top of the repository. Any other is a name in any folder.
- A pattern takes in everything in a folder that it matches. With a `/` at its end it matches only folders.
- One that starts with `!` keeps its files open. The last pattern that matches a file decides, and the built-in names stand before yours.
- An entry that is empty or starts with `#` says nothing. Nothing else has a meaning: no backslash, and no `[`.

A pattern has at most 256 characters, and at most 500 count. A renamed file is matched by its new path. Names and paths alone decide: no content is read, and no `.gitattributes`.

### The editor's command

`editor_command` is the program and its arguments, such as `foot vim +{line} {file}`. No shell reads it. Before anything is filled in, it is split once by these rules:

- Blanks separate arguments.
- What stands between two `'` or two `"` belongs to one argument, as it is.
- Nothing else has a meaning: no backslash, variable, `~` or `;`.

The program is a name on your `PATH` or a full path. In the arguments, `{file}` becomes the full path of the file, and `{line}` the number of the line. `{file}` is needed, and cannot stand in an argument that has a blank, as in `sh -c "vim {file}"`: a shell would run what a hostile branch calls a file.

## Remote repositories

A remote repository is read over ssh and has no checkout or uncommitted changes. Fetching runs `git` non-interactively on that host; if it needs a passphrase or sign-in, run `git fetch` in a terminal there once.

- The host is the name you give `ssh`, so `~/.ssh/config` decides the address, user and keys. Two names for one machine are two repositories.
- Proofread runs `ssh -o BatchMode=yes` and never asks for a password, passphrase or host key. When ssh needs one, connect once with `ssh <host>` in a terminal, then retry.
- The host must be Linux x86_64. The helper is installed on the first connect, and again after an update, into `~/.cache/proofread/remote/` (or `$XDG_CACHE_HOME/proofread/remote/`), and older copies there are removed. Looking up names there also fills `trees/` and `kept/` in `~/.cache/proofread/` (or `$XDG_CACHE_HOME/proofread/`). Nothing else on the host changes.
- Findings and marks stay on this device, so a review opens even when the host cannot be reached.

## GitHub

Limits:

| What | Limit |
| --- | --- |
| Files in a pull request | 300. GitHub lists no more and does not say when it cut the list, so a longer pull request is refused |
| Files read in full when a pull request opens | 40. Above that, a file is read when you open it |
| Commits listed for a pull request | 250 |
| A file side shown as text | 512 KiB. A line over 1000 bytes is not coloured |
| Lines one finding is on | 200, on one side of the file |
| A picture | 16 MiB, 2 MiB from GitHub, 64 KiB over SSH, and 16384 pixels a side |
| A PDF | As a picture. 500 pages are compared, as many as are drawn in 10 s, and the first 8 that differ are shown |
| A file side given to a plugin's file viewer | 4 MiB, 256 KiB from GitHub, 512 KiB over SSH. It has 10 s and 256 MiB of memory to answer |
| Findings in one review | 100, with 256 KiB of your words, in a request of at most 512 KiB |

A review is one `POST /repos/{owner}/{repo}/pulls/{n}/reviews` at the head you are reading. If the pull request has moved, nothing is sent until you update the review.

| Finding | Sent as |
| --- | --- |
| On a line or a run of lines | An inline comment on its current lines. A line outside GitHub's diff stops the request; it is never moved |
| On a file | Part of the review body, under the file's path. GitHub reviews have no file-level comments |
| On the whole change | Part of the review body, after the summary |
| On a line that an update could not find | Not sent. Place it on a line, or hand it off to an agent, which quotes it as written |

- **Nothing in Proofread retracts words sent to GitHub.** There is no way to edit, delete or withdraw a sent review or reply, and removing a finding leaves its record. A reaction or a resolved thread can be taken back; each is sent on one click, with no preview.
- **An attempt is recorded before it leaves**, and a review that cannot be recorded is not sent. Proofread never retries.
- **An attempt with no answer is "not confirmed".** Its findings are not treated as sent and are not sent again by themselves. Check the pull request, then settle it in the history at the bottom of the Finish review panel.
- **Send again…** posts a second copy. GitHub is not asked to deduplicate.

## When a review updates

A review stays at the revisions you opened it at until you press **Update review…**.

- A line finding moves to its new line only when the text of all its lines and two lines of context on each side are found at exactly one place in the same side of the same file. Otherwise it is listed as unmatched, and you keep it, place it or remove it.
- A Reviewed mark carries over only for a file whose change is identical: the same paths, contents and modes before and after. A marked file whose change differs needs another look.
- An update waits while a finding or a reply is open in its editor.

## Keys

Ctrl-K opens the command palette, which lists every command with its key. A command that cannot run says why. The single letters type text while a text field has the keyboard. On macOS, hold Cmd wherever this table says Ctrl.

| Keys | Action |
| --- | --- |
| Ctrl-K | Command palette |
| Ctrl-, | Settings |
| `?` / Cmd-? | Every key, in the settings (`?` or Cmd-? on macOS) |
| Ctrl-O / Ctrl-Shift-O | Open a repository / switch to one you visited |
| Ctrl-J | Switch review |
| Ctrl-Shift-P / Ctrl-Shift-D | Review a pull request / compare two branches |
| Ctrl-Shift-C / Ctrl-Shift-W / Ctrl-Shift-B | Check out a branch / choose a worktree / inspect a ref |
| Ctrl-R | Fetch remotes |
| Ctrl-B | Show or hide the sidebar |
| Ctrl-+ or Ctrl-= / Ctrl-- / Ctrl-0 | Zoom in / out / back to the normal size |
| H | Hide or show the sidebar row's ref in the graph |
| `/` | On a sidebar row: search only the commits on its branch or tag, or stop |
| Ctrl-L | Load more history |
| `/` or Ctrl-F, Enter / Shift-Enter, Down, Esc | Search the commits of the history, go to the next or previous one found, leave the field for the list, and empty the field |
| Ctrl-Up / Ctrl-Down | Previous or next branch tip in the commit list |
| Shift-Up / Shift-Down, Esc | Extend a range of commits, and leave it |
| Enter, Shift-F10, Menu | The selected commit's Review menu. With a range selected, Enter reviews it |
| Ctrl-P / Ctrl-N | Compare a merge commit with its previous or next parent |
| Ctrl-Shift-F / Ctrl-Shift-R | Follow the selected file through history / return |
| Ctrl-G | Go to a changed file by name |
| Ctrl-Shift-E | Open the file in your [editor](#the-editors-command), at the selected line or the first change |
| `[` `]` / `p` `n` | Previous or next file / change |
| `o` / `v` | One scroll or one file at a time / unified or split |
| `w` | Show or hide whitespace changes |
| Enter / Esc | File list to diff / diff back to the list |
| Up, Down / Shift-Up, Shift-Down | Move the selected line in the diff / extend it to a run of lines. With the mouse: drag over the line numbers, or Shift-click one |
| `r` / `u` | Mark the file Reviewed and go to the next unreviewed one / remove the mark |
| `c` / Shift-`C` | Write a finding on the selected lines / on the file |
| `e` | Edit the finding under the selected line |
| Ctrl-Enter / Esc | In the finding editor: save / close and keep the text |
| Ctrl-B / Ctrl-I / Ctrl-E | In a text field: bold, italic or code on the selection or the word at the cursor |
| Ctrl-V | In a text field over selected words: a pasted web address makes them a link |
| Enter, Shift-Enter / Tab, Shift-Tab | In a text field on a list item: continue the list / a plain line; indent / outdent the item |
| `d` or F12 / Shift-`D` or Shift-F12 | On a line of code: look up where a name is defined / used. With the mouse: Ctrl-click the name |
| Left, Right, Enter, Esc | While a name on the line is being chosen: the one before or after it, look it up, stop |
| `d` or F12 / Shift-`D` / Esc | In the definition under a line: open the definitions / show the uses / close it |
| Up, Down / Enter | In a list of several definitions: move / show the one it is on |
| Up, Down, Home, End / Left, Right / Enter / Esc | In the list of definitions or uses: move / fold and unfold a group / show it in the diff, or go to its file beside the list if the diff does not have it / close |
| `d` or F12 / Shift-`D` or Shift-F12 | In that list: the definitions / the uses |
| Alt-Left / Alt-Right | Back to the line or the list you came from / forward again |
| `f` / `t` | Next finding / next thread that is not resolved |
| Ctrl-Shift-H | Show or hide the commits of the review |
| Up / Down, Shift-Up / Shift-Down, Esc | In the commits of the review: show one commit, extend it to a run of them, show all changes again |
| Ctrl-Shift-T | Switch between the merge base and tip to tip |
| Ctrl-Shift-U | Update the review to the announced revision |
| Ctrl-Shift-N | Review what is new on the branch whose review you touched last |
| `s` | Finish review |
| `1` / `2` / `3` | In Finish review: Comment / Approve / Request changes |
| Ctrl-Shift-Enter | Send the review, or post the reply being confirmed |
| Cmd-W | Close the window (macOS) |
| Cmd-M | Minimize the window (macOS) |
| Ctrl-Cmd-F | Toggle full screen (macOS) |
| Ctrl-Q | Quit. Text being typed is saved with the draft first |

A search of the commits is at most 4096 bytes long, and a word, phrase, pattern or value in it at most 256 characters. A commit is found by what it adds or removes against its first parent; a merge only by its message.

On macOS, closing the last window leaves Proofread running in the Dock. Click its Dock icon for a new window, or press Cmd-Q to quit.

## Plugins

A plugin is a directory with a `gpui-shell.json` manifest and a JavaScript entry module. `plugins/` holds the bundled ones (GitHub, the Markdown handoff, and the viewers for lockfiles, notebooks and translations) and `fixtures/` a runnable example of every kind of contribution; `EXAMPLES` in `crates/proofread/tests/integration/support/plugins.rs` lists them. The functions a plugin may import are `HOST_MODULE_DECLARATIONS` in `crates/proofread-extensions/src/host.rs`. What can be set for it is in a `proofread-plugin.json` beside its manifest; `crates/proofread-preferences/src/declaration.rs` describes the file: at most 64 KB and 32 settings.

A plugin is trusted with the review data it is given: the contracts are not a sandbox. To try one without touching your own data, inside `nix develop`:

```sh
data="$(mktemp -d)"
mkdir -p "$data/proofread/plugins"
cp -r fixtures/text-viewer-plugin "$data/proofread/plugins/"
XDG_DATA_HOME="$data" XDG_CONFIG_HOME="$data/config" PROOFREAD_BUNDLED_PLUGINS="$PWD/plugins" cargo run --locked -p proofread-app
```

Then open the plugin under Plugins in the settings and choose **Approve and load**.

## Verify

On Linux, the `just` recipes enter the pinned shell themselves; on macOS, they use the tools on `PATH`. `just --list` shows them all.

```sh
just t proofread-theme       # one crate's tests; add a filter to narrow
just ui-test navigation      # one module of the proofread integration target
just check                   # formatting, Clippy, crate boundaries, house lints, spelling, unused dependencies, the Home Manager module
just test                    # workspace tests
just gate                    # check, then test: the full verification before handing work back
```

`nix build` builds the wrapped package, and on x86_64 `nix build .#proofread-remote` the static remote helper alone. [AGENTS.md](AGENTS.md) maps a change to the tests to start with.
