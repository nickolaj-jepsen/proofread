---
name: proofread-session
description: 'Run and drive Proofread to see a change working: on Linux in a private headless sway and on macOS in a GPUI Kit background driver with offscreen screenshots; find, click, type, press keys, resize, switch light or dark, and take pictures, with nothing appearing on the owner''s desktop by default. Use when asked to run, launch, screenshot or look at the app, to check a visible change by eye, or to click through a flow. Never start the app any other way.'
---

# Proofread session

A session is this worktree's debug app, built with the Kit's driver, with throwaway state.
On Linux it runs in a private headless sway; on macOS it runs under the Kit's driver in the
background and takes offscreen screenshots. Run every recipe inside the dev shell
(`nix develop -c just …`) on Linux; on macOS the just recipes run with the macOS toolchain and
`cargo`/`python3` on `PATH` (the dev shell's script execs `bash` directly on Darwin).

## Recipes

| Recipe | What it does |
| --- | --- |
| `just ui-start <sample\|branch\|pr\|remote\|remote-install>` | On Linux, builds the app, starts sway and the app, opens the scenario. On macOS, builds the app, starts it on the driver socket in the background, opens `sample`. Prints the socket and log paths. |
| `just ui <command…>` | Sends one driver command, prints its one-line JSON reply (`"ok":true` or `"ok":false,"error":…`). Same on both platforms. |
| `just ui-shot <file.png>` | On Linux, takes a picture of the app's window with `grim`. On macOS, sends the driver's `screenshot` command for the absolute path and saves an offscreen screenshot. |
| `just ui-stop` | Stops the session and removes its folder. On Linux stops the app and its sway; on macOS stops only the recorded app pid. Also clears one whose processes died. |

Scenarios:

- `sample`: the built-in sample review, opened.
- `branch`: a generated repository restored into its branch review `review-keyed-store` into `main`.
- `pr`: pull request 12 of `octo/proofread`, opened, with a thread, served by the stand-in GitHub on
  127.0.0.1 with a made-up token. No real forge or account is involved.
- `remote`: a generated repository opened from the command line as `ssh://localhost/<path>`,
  read through this checkout's helper `proofread-remote`. `scripts/ssh-loopback.sh` plays ssh
  (the session has no keys or agent), so no real ssh connection is made.
- `remote-install`: as `remote`, with the static helper from `nix build .#proofread-remote`.
  The app installs it into the session's empty home (`~/.cache/proofread/remote/`) as it does
  on a first connect to a host, and shows the repository's history.

On macOS only `sample` is supported. The other scenario names, and an unknown name, fail clearly
as unsupported rather than pretending to work.

## macOS background and visible fallback

On macOS the driver keeps the app in the background by default, so the window need not appear on
screen, does not take focus from your work, and screenshots are rendered offscreen with Metal.
To watch the running app instead, start the session with `PROOFREAD_UI_FOREGROUND=1`:

```
PROOFREAD_UI_FOREGROUND=1 just ui-start sample
```

That sets `GPUI_KIT_DRIVER_FOREGROUND=1` for the app and sends `foreground on` after the driver
is ready. The driver commands `foreground on` and `foreground off` also switch at runtime. Native
menus are not testable through this driver.

## Driver commands

Arguments with spaces are quoted for you: `just ui find 'label:Open sample review'`.

- `windows`: lists windows (id, size). `target <id|title>` picks one.
- `find <selector>`: `count` and `elements` (role, label, value, bounds, visible, focused, disabled).
- `click <target> [left|right|middle] [count=N] [mods=cmd,shift]`; `move`, `down`, `up` take the same.
- `drag <from> <to> [steps=N]`; `scroll <target> <dx> <dy> [pixel|line]`.
- `key <keystroke>…` (`ctrl-k`, `escape`, `enter`, `ctrl-shift-p`); `type <text>` (`\n` is Enter).
- `resize <w> <h>`; `appearance light|dark`; `wait <ms>`; `frame [n]` (let it draw); `quit`.

A target is `x y` (logical pixels from the window's top-left) or a selector. Selector forms:
`label:"Commands"` (exact accessible label), `id:proofread-commands`, `role:button`. Narrow with
`within=<id>` and `nth=N` (0-based). A role is an exact name: `role:text-input`, not `textbox`.
Several matches make `click` fail with a list of paths; add `nth=` or use a label. `find` with
no match is ok with `count:0`: check the count, not `ok`. `find role:button` lists every
button, a quick way to learn the labels.

Not available here: `record` (needs `ffmpeg`, which the shell lacks), and `screenshot` fails on
Linux (use `just ui-shot`, which uses `grim` there). On macOS `screenshot` is the way `just
ui-shot` works and takes an absolute path.

## Example: the palette, typed into, photographed

```
nix develop -c just ui-start sample
nix develop -c just ui click 'label:Commands'
nix develop -c just ui type review
nix develop -c just ui find role:text-input     # value is "review"
nix develop -c just ui appearance dark
nix develop -c just ui resize 900 600
nix develop -c just ui frame 2
nix develop -c just ui-shot /tmp/palette.png     # then read the PNG
nix develop -c just ui-stop
```

On macOS run the same `just` commands without the `nix develop -c` prefix.

## Where things are

The session folder is mode 0700 and named by the start output. On Linux it is
`$XDG_RUNTIME_DIR/proofread-ui/<key>/`; on macOS it is the same under `XDG_RUNTIME_DIR` when that
is set, otherwise `$HOME/Library/Caches/proofread-ui/<key>/`. It holds `app.log`, `driver.sock`
and `scenario`, plus `sway.log` on Linux and `github.log` for `pr` (the stand-in's printed
request lines; each ends `credential: made-up token`, `none` or `another credential (not shown)`,
never the credential itself, and a start that saw another credential fails). The app starts
with an isolated home and XDG state/config/data/cache/temp folders inside the session folder and
no inherited GitHub credentials; all of it vanishes on stop.

## Rules

- One session per worktree; a second `ui-start` is refused. Stop it with `just ui-stop` when done.
- Never `cargo run -p proofread-app` or `nix run`: they open a window on the owner's desktop.
- Stop only through `just ui-stop`; never `pkill` or `killall`.
- On macOS only `sample` is available; the app is in the background unless you set
  `PROOFREAD_UI_FOREGROUND=1` for a visible fallback session.
- `ui-start` builds the app and can wait for other builds; give it time.
- A command with no session, or an unknown scenario, fails with one line saying so. A failed
  macOS start shows the app log and removes the session folder; a stale session is cleared with
  `just ui-stop`.
