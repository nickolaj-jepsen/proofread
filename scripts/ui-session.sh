#!/usr/bin/env bash
# A development session: this checkout's app in a private headless sway, driven
# through the Kit's driver. Nothing appears on the desktop you are using.
#
#   ui-session.sh start <scenario>   build the app with the driver, start sway and the app
#   ui-session.sh cmd <command...>   send one driver command; print its JSON reply
#   ui-session.sh shot <file.png>    take a picture of the app's window with grim
#   ui-session.sh stop               stop the session, also one whose processes died
#
# Scenarios: sample (the built-in sample review); branch (a generated repository
# restored straight into its branch review, `review-keyed-store` into `main`); pr
# (pull request 12 of octo/proofread, served with a thread by the stand-in GitHub,
# crate `proofread-github-standin`, on 127.0.0.1 with its made-up token); remote
# (a generated repository opened as `ssh://localhost/<path>`, read through this
# checkout's helper `proofread-remote`, started by scripts/ssh-loopback.sh in
# place of ssh); remote-install (as remote, with the static helper from `nix build
# .#proofread-remote`, installed by the app into the session's empty home).
#
# One session per checkout. Its folder, under $XDG_RUNTIME_DIR/proofread-ui/, holds
# sway's runtime folder, the app's throwaway home, state, config and data folders,
# the driver socket, the logs and the recorded process ids. Sway and the app start
# with an empty environment plus what this script names, so they never reach the
# desktop's compositor, D-Bus session or credentials. Run inside the dev shell: it
# supplies sway, grim and Mesa's software Vulkan driver.
set -euo pipefail

die() {
  echo "ui: $*" >&2
  exit 1
}

# Never a shared folder such as /tmp: another user could own the session folder there.
[ -n "${XDG_RUNTIME_DIR:-}" ] || die "XDG_RUNTIME_DIR is not set; a session needs your private runtime folder"
worktree=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
key=$(printf '%s' "$worktree" | sha256sum | cut -c1-12)
session=$XDG_RUNTIME_DIR/proofread-ui/$key
run=$session/run
socket=$session/driver.sock

# Each scenario has `prepare_<name>` (before launch: state on disk, extra app
# environment in `app_env`, the app's arguments in `app_args`) and `open_<name>`
# (through the driver once it answers).
prepare_sample() { :; }
open_sample() {
  send 'click label:"Open sample review"' >/dev/null || die "the sample review did not open"
}


# A generated repository (scripts/make-repo.sh) in the session's folder, and a workspace
# document that restores into its branch review, as a restart does.
prepare_branch() {
  local repo=$session/repo git_dir main feature
  "$worktree/scripts/make-repo.sh" "$repo" >/dev/null || die "the repository could not be generated"
  git_dir=$(cd "$repo/.git" && pwd -P)
  main=$(git -C "$repo" rev-parse main)
  feature=$(git -C "$repo" rev-parse review-keyed-store)
  mkdir -p "$session/state/proofread"
  cat >"$session/state/proofread/workspace.json" <<JSON
{"version":2,"recent_repositories":[{"repository":"$git_dir","name":"proofread","worktree":"$repo"}],
 "active":{"repository":"$git_dir","worktree":"$repo"},
 "review":{"branch":{"repository":"$git_dir","target":{"name":"main","id":"$main"},"feature":{"name":"review-keyed-store","id":"$feature"},"mode":"merge-base"},"tab":"files"}}
JSON
}
# The app restores into the review by itself; wait for the review header.
open_branch() {
  for _ in $(seq 60); do
    send 'find label:"review-keyed-store into main"' 2>/dev/null | grep -q '"count":[1-9]' && return 0
    sleep 0.5
  done
  die "the app did not restore into the branch review"
}

# A generated repository named on the command line as `ssh://localhost/<path>`. The
# session has no ssh keys or agent, so the loopback stand-in plays ssh and runs the
# helper this checkout builds, in place.
prepare_remote() {
  local repo=$session/repo target helper
  "$worktree/scripts/make-repo.sh" "$repo" >/dev/null || die "the repository could not be generated"
  (cd "$worktree" && cargo build --locked -p proofread-remote) || die "the helper did not build"
  target=$(target_directory)
  helper=$target/debug/proofread-remote
  [ -x "$helper" ] || die "no helper at $helper after the build"
  app_env=(PROOFREAD_SSH="$worktree/scripts/ssh-loopback.sh" PROOFREAD_REMOTE_HELPER="$helper")
  app_args=("ssh://localhost$repo")
}
# The app opens the address by itself; wait for the newest commit's row.
open_remote() {
  for _ in $(seq 60); do
    send 'find "label:Keep one review-keyed file store for drafts, coverage and publications"' 2>/dev/null |
      grep -q '"count":[1-9]' && return 0
    sleep 0.5
  done
  die "the remote repository's history did not show ($session/app.log)"
}

# As `remote`, but the helper is the static one Nix builds (`nix build
# .#proofread-remote`), and the app installs it into the session's empty home,
# under ~/.cache/proofread/remote/, through the loopback stand-in and fish as the
# login shell when the dev shell has it.
prepare_remote-install() {
  local repo=$session/repo helper
  "$worktree/scripts/make-repo.sh" "$repo" >/dev/null || die "the repository could not be generated"
  nix build "$worktree#proofread-remote" -o "$session/static-helper" || die "the static helper did not build"
  helper=$(readlink -f "$session/static-helper")/bin/proofread-remote
  [ -x "$helper" ] || die "no static helper at $helper"
  [ ! -e "$session/home/.cache" ] || die "the session's home already has a cache"
  app_env=(PROOFREAD_SSH="$worktree/scripts/ssh-loopback.sh" PROOFREAD_REMOTE_HELPER="$helper"
    SHELL="$(command -v fish || echo /bin/sh)")
  app_args=("ssh://localhost$repo")
}
open_remote-install() {
  open_remote
  echo "installed: $(ls "$session/home/.cache/proofread/remote/")"
}

# The stand-in GitHub on a free port of 127.0.0.1, its made-up token kept as the
# app's GitHub account in the session's own data folder (where the app keeps an
# account it is given), and a generated repository whose remote names the pull
# request's repository, so the picker can list the pull requests waiting.
prepare_pr() {
  local target standin repo git_dir token url="" accounts=$session/data/proofread/accounts
  (cd "$worktree" && cargo build --locked -p proofread-github-standin) || die "the stand-in GitHub did not build"
  target=$(target_directory)
  standin=$target/debug/proofread-github-standin
  [ -x "$standin" ] || die "no stand-in GitHub at $standin after the build"
  env -i "$(command -v setsid)" "$standin" --port 0 </dev/null >"$session/github.log" 2>&1 &
  record github $!
  for _ in $(seq 100); do
    url=$(head -n 1 "$session/github.log")
    [[ $url =~ ^http://127\.0\.0\.1:[0-9]+$ ]] && break
    url=""
    recorded github >/dev/null || break
    sleep 0.1
  done
  [ -n "$url" ] || die "the stand-in GitHub did not print its address"

  mkdir -p -m 700 "$session/data/proofread" "$accounts"
  token=$(standin_token) || die "the stand-in's token is not in its scenario"
  # An account file holds the origin it was connected for, then the token: the
  # app sends the token to that origin only.
  (umask 077 && printf '%s\n%s\n' "$url" "$token" >"$accounts/github.token")

  repo=$session/repo
  "$worktree/scripts/make-repo.sh" "$repo" >/dev/null || die "the repository could not be generated"
  git -C "$repo" remote add origin https://github.com/octo/proofread.git
  git_dir=$(cd "$repo/.git" && pwd -P)
  mkdir -p "$session/state/proofread"
  cat >"$session/state/proofread/workspace.json" <<JSON
{"version":2,"recent_repositories":[{"repository":"$git_dir","name":"proofread","worktree":"$repo"}],
 "active":{"repository":"$git_dir","worktree":"$repo"}}
JSON
  app_env=(PROOFREAD_GITHUB_API_URL="$url")
  echo "$url" >"$session/github.url"
}
# Open the pull request by its address, as a reviewer does (Ctrl+Shift+P), and wait
# for its title.
open_pr() {
  send 'key ctrl-shift-p' >/dev/null || die "the pull request dialog did not open"
  send 'type "https://github.com/octo/proofread/pull/12"' >/dev/null || die "the pull request's address could not be typed"
  send 'key enter' >/dev/null || die "the pull request dialog did not take the address"
  for _ in $(seq 60); do
    if send 'find "label:Follow a renamed file in the reader"' 2>/dev/null | grep -q '"count":[1-9]'; then
      # The session's account holds only the made-up token; anything else reached the stand-in.
      ! grep -q 'credential: another credential' "$session/github.log" ||
        die "the stand-in received a credential that is not its made-up token ($session/github.log)"
      return 0
    fi
    sleep 0.5
  done
  die "the pull request did not open (stand-in's requests: $session/github.log)"
}

# The stand-in's made-up token, read from its own source so the two never differ.
standin_token() {
  sed -n 's/^pub const TOKEN: \&str = "\(fake-[a-z-]*\)";$/\1/p' "$worktree/crates/proofread-github-standin/src/scenario.rs" | grep .
}

target_directory() {
  (cd "$worktree" && cargo metadata --locked --offline --no-deps --format-version 1 |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
}

scenarios() { declare -F | sed -n 's/^declare -f open_//p' | tr '\n' ' ' | sed 's/ $//'; }

# Prints the driver's reply line; fails when the reply is not ok.
send() {
  python3 - "$socket" "$1" <<'PY'
import json, socket, sys
path, line = sys.argv[1], sys.argv[2]
try:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(120)
        s.connect(path)
        s.sendall(line.encode() + b"\n")
        reply = b""
        while not reply.endswith(b"\n"):
            chunk = s.recv(65536)
            if not chunk:
                break
            reply += chunk
except OSError as error:
    sys.exit(f"ui: the session's app is not answering ({error})")
reply = reply.decode().strip()
print(reply)
try:
    ok = json.loads(reply).get("ok") is True
except ValueError:
    ok = False
sys.exit(0 if ok else 1)
PY
}

# A recorded process: "<pid> <start time>", so a reused pid is never taken for it.
start_time() { sed 's/^.*) //' "/proc/$1/stat" 2>/dev/null | cut -d' ' -f20; }
record() { echo "$2 $(start_time "$2")" >"$session/$1.pid"; }
recorded() {
  local pid when
  [ -s "$session/$1.pid" ] || return 1
  read -r pid when <"$session/$1.pid"
  [ -n "$when" ] && [ "$(start_time "$pid")" = "$when" ] && echo "$pid"
}
# Each process was started as the leader of its own session and group: stop the group.
stop_recorded() {
  local pid
  pid=$(recorded "$1") || return 0
  kill -TERM -- "-$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
  for _ in $(seq 50); do
    recorded "$1" >/dev/null || return 0
    sleep 0.1
  done
  kill -KILL -- "-$pid" 2>/dev/null || kill -KILL "$pid" 2>/dev/null || true
}

stop_session() {
  [ -d "$session" ] || return 0
  stop_recorded app
  stop_recorded sway
  stop_recorded github
  rm -rf -- "$session"
}

# A start that fails shows the end of both logs, then removes everything it started.
abandon_start() {
  local log
  for log in sway app github; do
    [ -s "$session/$log.log" ] || continue
    echo "--- $log.log" >&2
    # A panic's message, not the end of its backtrace.
    grep -m1 -A1 'panicked' "$session/$log.log" >&2 || tail -n 5 "$session/$log.log" >&2
  done
  stop_session
  echo "ui: the session is stopped" >&2
}

need_session() {
  [ -d "$session" ] || die "no session for this checkout (start one with: just ui-start sample)"
}

start() {
  local scenario=${1:-}
  declare -F "open_$scenario" >/dev/null || die "unknown scenario '${scenario}' (known: $(scenarios))"
  if [ -d "$session" ]; then
    if pid=$(recorded app); then
      die "a session is already running for this checkout (app pid $pid); stop it with: just ui-stop"
    fi
    die "a stopped session is still recorded for this checkout; clear it with: just ui-stop"
  fi
  for tool in sway swaymsg grim python3 cargo; do
    command -v "$tool" >/dev/null || die "$tool is missing; run inside the dev shell (nix develop)"
  done
  local icd=${PROOFREAD_SOFTWARE_VULKAN_ICD:-}
  [ -f "$icd" ] || die "no software Vulkan driver (PROOFREAD_SOFTWARE_VULKAN_ICD); run inside the dev shell"

  (cd "$worktree" && cargo build --locked -p proofread-app --features driver)
  local target bin
  target=$(target_directory)
  bin=$target/debug/proofread
  [ -x "$bin" ] || die "no app at $bin after the build"

  mkdir -p "$(dirname "$session")"
  mkdir -m 700 "$session" || die "a session is already starting for this checkout"
  trap 'abandon_start' EXIT
  mkdir -m 700 "$run"
  mkdir -p "$session"/{home,state,config,data,cache}
  echo "$scenario" >"$session/scenario"

  cat >"$session/sway.conf" <<'CONF'
output HEADLESS-1 resolution 1440x900 position 0,0
default_border none
xwayland disable
for_window [app_id=".*"] floating enable, move position 0 0
CONF
  env -i PATH="$PATH" HOME="$session/home" XDG_RUNTIME_DIR="$run" \
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
    setsid sway -c "$session/sway.conf" </dev/null >"$session/sway.log" 2>&1 &
  record sway $!
  local display=""
  for _ in $(seq 100); do
    display=$(cd "$run" && find . -maxdepth 1 -name 'wayland-[0-9]*' -type s -printf '%f\n' | head -1)
    [ -n "$display" ] && break
    sleep 0.1
  done
  [ -n "$display" ] || die "sway did not start"
  echo "$display" >"$session/display"

  app_env=()
  app_args=()
  "prepare_$scenario"
  env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" FONTCONFIG_FILE="${FONTCONFIG_FILE:-}" \
    LANG="${LANG:-C.UTF-8}" RUST_BACKTRACE=1 ${RUST_LOG:+RUST_LOG="$RUST_LOG"} \
    HOME="$session/home" XDG_STATE_HOME="$session/state" XDG_CONFIG_HOME="$session/config" \
    XDG_DATA_HOME="$session/data" XDG_CACHE_HOME="$session/cache" \
    XDG_RUNTIME_DIR="$run" WAYLAND_DISPLAY="$display" \
    VK_DRIVER_FILES="$icd" VK_ICD_FILENAMES="$icd" \
    GPUI_KIT_DRIVER="socket:$socket" PROOFREAD_BUNDLED_PLUGINS="$worktree/plugins" \
    "${app_env[@]}" \
    setsid "$bin" "${app_args[@]}" </dev/null >"$session/app.log" 2>&1 &
  record app $!
  local app
  app=$(recorded app) || die "the app exited at once"

  # The app must see only the private compositor. Until `env` and `setsid` have
  # exec'd the app, the pid's environment is this script's: wait for the app first.
  local environ exe="" want
  want=$(readlink -f "$bin")
  for _ in $(seq 100); do
    exe=$(readlink -f "/proc/$app/exe" 2>/dev/null) || exe=""
    [ "$exe" = "$want" ] && break
    recorded app >/dev/null || die "the app exited at once"
    sleep 0.1
  done
  [ "$exe" = "$want" ] || die "the session's process did not become the app within 10 s"
  environ=$(tr '\0' '\n' <"/proc/$app/environ")
  if ! grep -qx "WAYLAND_DISPLAY=$display" <<<"$environ" || ! grep -qx "XDG_RUNTIME_DIR=$run" <<<"$environ" ||
    grep -q '^DISPLAY=' <<<"$environ" || grep -Eq '^(GH|GITHUB)_TOKEN=' <<<"$environ"; then
    die "the app's environment is not the private session's"
  fi

  local ready=""
  for _ in $(seq 240); do
    recorded app >/dev/null || break
    if [ -S "$socket" ] && send windows >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 0.5
  done
  [ -n "$ready" ] || die "the app's driver did not answer"
  "open_$scenario"
  trap - EXIT

  echo "session: $scenario, app pid $app, sway pid $(recorded sway)"
  echo "socket: $socket"
  echo "logs: $session/app.log $session/sway.log"
  local github
  if github=$(recorded github); then
    echo "stand-in GitHub: $(cat "$session/github.url"), pid $github"
    echo "stand-in requests: $session/github.log"
  fi
}

# Arguments are joined into one command line; one that holds a space and no quote
# is quoted, so `just ui find 'label:Open sample review'` reaches the driver whole.
cmd() {
  need_session
  [ $# -gt 0 ] || die "no command (for example: just ui windows)"
  local line="" arg
  for arg in "$@"; do
    if [[ $arg =~ [[:space:]] && $arg != *[\"\']* ]]; then
      arg="\"$arg\""
    fi
    line+="${line:+ }$arg"
  done
  recorded app >/dev/null || die "the session's app has exited; clear it with: just ui-stop"
  send "$line"
}

shot() {
  need_session
  local out=${1:-}
  [ -n "$out" ] || die "no file (for example: just ui-shot palette.png)"
  local app sway_socket geometry
  app=$(recorded app) || die "the session's app is not running; clear it with: just ui-stop"
  sway_socket=$(find "$run" -maxdepth 1 -name 'sway-ipc.*.sock' | head -1)
  geometry=$(swaymsg -s "$sway_socket" -t get_tree | python3 -c '
import json, sys
pid = int(sys.argv[1])
def walk(node):
    if node.get("pid") == pid and node.get("type") in ("con", "floating_con"):
        r = node["rect"]
        print("%d,%d %dx%d" % (r["x"], r["y"], r["width"], r["height"]))
        sys.exit(0)
    for child in node.get("nodes", []) + node.get("floating_nodes", []):
        walk(child)
walk(json.load(sys.stdin))
sys.exit(1)' "$app") || die "the app has no window in the session's sway"
  env -i XDG_RUNTIME_DIR="$run" WAYLAND_DISPLAY="$(cat "$session/display")" \
    "$(command -v grim)" -g "$geometry" "$out"
  echo "$out: ${geometry#* }"
}

stop() {
  need_session
  local app sway github
  app=$(recorded app) || app="none (exited)"
  sway=$(recorded sway) || sway="none (exited)"
  github=$(recorded github) || github=""
  stop_session
  echo "stopped: app $app, sway $sway${github:+, stand-in GitHub $github}"
}

verb=${1:-}
[ $# -gt 0 ] && shift
case $verb in
  start) start "$@" ;;
  cmd) cmd "$@" ;;
  shot) shot "$@" ;;
  stop) stop ;;
  *) die "usage: ui-session.sh start <scenario> | cmd <command...> | shot <file.png> | stop" ;;
esac
