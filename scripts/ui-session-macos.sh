#!/usr/bin/env bash
# A development session on macOS: this checkout's app, built with the Kit's
# driver, in a private per-worktree session folder. The driver keeps the app in
# the background and saves offscreen screenshots, so nothing takes the
# foreground on the desktop you are using.
#
#   ui-session-macos.sh start <scenario>   build the app with the driver and start it on a socket
#   ui-session-macos.sh cmd <command...>   send one driver command; print its JSON reply
#   ui-session-macos.sh shot <file.png>    save the driver's offscreen screenshot
#   ui-session-macos.sh stop               stop only the recorded app and remove the session
#
# On macOS only the `sample` scenario is supported. The session folder is
# `$XDG_RUNTIME_DIR/proofread-ui/<key>` when XDG_RUNTIME_DIR is set, otherwise
# `$HOME/Library/Caches/proofread-ui/<key>`, and is mode 0700. The app gets its
# own home, XDG folders and TMPDIR and no inherited environment or credentials.
# The app stays in the background by default; set PROOFREAD_UI_FOREGROUND=1 to
# let it become active and show its window.
set -euo pipefail

die() {
  echo "ui: $*" >&2
  exit 1
}

[ -n "${HOME:-}" ] || die "HOME is not set; a session needs a private per-user folder"
worktree=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
# Never a shared folder such as /tmp: another user could own the session folder there.
if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
  session_root=$XDG_RUNTIME_DIR/proofread-ui
else
  session_root=$HOME/Library/Caches/proofread-ui
fi
key=$(printf '%s' "$worktree" | cksum | awk '{print $1 "-" $2}')
session=$session_root/$key
run=$session/run
socket=$session/driver.sock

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

# A recorded process: "<pid> <start time>" from macOS ps, so a reused pid is
# never taken for it. The start time is normalized to one token; a zombie is
# not treated as running.
start_time() {
  local state
  state=$(LC_ALL=C ps -p "$1" -o stat= 2>/dev/null | tr -d ' ') || return 1
  [ -n "$state" ] || return 1
  case $state in
    Z*) return 1 ;;
  esac
  LC_ALL=C ps -p "$1" -o lstart= 2>/dev/null |
    tr -s ' ' '_' | sed 's/^_*//; s/_*$//'
}
record() {
  local pid=$2 when="" i=0
  while [ "$i" -lt 10 ]; do
    when=$(start_time "$pid") || when=""
    [ -n "$when" ] && break
    sleep 0.05
    i=$((i + 1))
  done
  printf '%s %s\n' "$pid" "$when" >"$session/$1.pid"
}
recorded() {
  local pid when now
  [ -s "$session/$1.pid" ] || return 1
  read -r pid when <"$session/$1.pid" || return 1
  [ -n "${pid:-}" ] && [ -n "${when:-}" ] || return 1
  now=$(start_time "$pid") || return 1
  [ "$now" = "$when" ] && echo "$pid"
}

# Only the recorded app pid is ever signalled, and only after ps confirms it is
# still the process that was recorded.
stop_recorded_app() {
  local pid i
  pid=$(recorded app) || return 0
  kill -TERM "$pid" 2>/dev/null || true
  i=0
  while [ "$i" -lt 100 ]; do
    recorded app >/dev/null || return 0
    sleep 0.1
    i=$((i + 1))
  done
  pid=$(recorded app) || return 0
  kill -KILL "$pid" 2>/dev/null || true
  i=0
  while [ "$i" -lt 20 ]; do
    recorded app >/dev/null || return 0
    sleep 0.1
    i=$((i + 1))
  done
}

stop_session() {
  [ -d "$session" ] || return 0
  stop_recorded_app
  rm -rf "$session"
}

# A start that fails shows the end of the log, then removes everything it started.
abandon_start() {
  if [ -s "$session/app.log" ]; then
    echo "--- app.log" >&2
    grep -m1 -A1 'panicked' "$session/app.log" >&2 || tail -n 20 "$session/app.log" >&2
  fi
  stop_session
  echo "ui: the session is stopped" >&2
}

need_session() {
  [ -d "$session" ] || die "no session for this checkout (start one with: just ui-start sample)"
}

target_directory() {
  (cd "$worktree" && cargo metadata --locked --offline --no-deps --format-version 1 |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
}

start() {
  local scenario=${1:-}
  if [ -z "$scenario" ]; then
    die "no scenario (on macOS only: sample)"
  fi
  if [ "$scenario" != sample ]; then
    die "scenario '$scenario' is not supported on macOS (only: sample)"
  fi
  local socket_bytes
  socket_bytes=$(printf '%s' "$socket" | wc -c | tr -d ' ')
  if [ "$socket_bytes" -ge 104 ]; then
    die "the driver socket path is $socket_bytes bytes; macOS allows 103 ($socket). Unset XDG_RUNTIME_DIR or use a shorter session path"
  fi
  if [ -d "$session" ]; then
    local pid
    if pid=$(recorded app); then
      die "a session is already running for this checkout (app pid $pid); stop it with: just ui-stop"
    fi
    if [ -s "$session/app.log" ]; then
      echo "--- $session/app.log" >&2
      tail -n 10 "$session/app.log" >&2
    fi
    die "a stopped session is still recorded for this checkout; clear it with: just ui-stop"
  fi
  local tool
  for tool in python3 cargo; do
    command -v "$tool" >/dev/null || die "$tool is missing"
  done

  (cd "$worktree" && cargo build --locked -p proofread-app --features driver) ||
    die "the app did not build"
  local target bin
  target=$(target_directory) || die "the target directory could not be read"
  bin=$target/debug/proofread
  [ -x "$bin" ] || die "no app at $bin after the build"

  umask 077
  mkdir -p "$session_root" || die "the session folder could not be created: $session_root"
  mkdir -m 700 "$session" || die "a session is already starting for this checkout"
  trap 'abandon_start' EXIT
  mkdir -m 700 "$run"
  mkdir -p "$session/home" "$session/state" "$session/config" "$session/data" \
    "$session/cache" "$session/tmp"
  echo "$scenario" >"$session/scenario"

  local foreground=${PROOFREAD_UI_FOREGROUND:-}
  [ "$foreground" = 1 ] || foreground=""
  env -i PATH="$PATH" LANG="${LANG:-en_US.UTF-8}" RUST_BACKTRACE=1 \
    ${RUST_LOG:+RUST_LOG="$RUST_LOG"} \
    HOME="$session/home" \
    XDG_STATE_HOME="$session/state" XDG_CONFIG_HOME="$session/config" \
    XDG_DATA_HOME="$session/data" XDG_CACHE_HOME="$session/cache" \
    XDG_RUNTIME_DIR="$run" TMPDIR="$session/tmp" \
    GPUI_KIT_DRIVER="socket:$socket" \
    PROOFREAD_BUNDLED_PLUGINS="$worktree/plugins" \
    ${foreground:+GPUI_KIT_DRIVER_FOREGROUND=1} \
    "$bin" </dev/null >"$session/app.log" 2>&1 &
  record app $!
  local app
  app=$(recorded app) || die "the app exited at once"

  local ready="" i=0
  while [ "$i" -lt 1200 ]; do
    recorded app >/dev/null || break
    if [ -S "$socket" ] && send windows >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 0.1
    i=$((i + 1))
  done
  [ -n "$ready" ] || die "the app's driver did not answer (log: $session/app.log)"
  if [ -n "$foreground" ]; then
    send 'foreground on' >/dev/null || die "the app did not come to the foreground"
  fi
  send 'click label:"Open sample review"' >/dev/null || die "the sample review did not open"
  trap - EXIT

  echo "session: sample, app pid $app"
  if [ -n "$foreground" ]; then
    echo "foreground: on (GPUI_KIT_DRIVER_FOREGROUND=1)"
  else
    echo "foreground: off (background; set PROOFREAD_UI_FOREGROUND=1 to show it)"
  fi
  echo "session folder: $session"
  echo "socket: $socket"
  echo "logs: $session/app.log"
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
  recorded app >/dev/null || die "the session's app is not running; clear it with: just ui-stop"
  local dir base abs arg
  dir=$(cd "$(dirname "$out")" 2>/dev/null && pwd) || die "no folder for the picture: $(dirname "$out")"
  base=$(basename "$out")
  abs=$dir/$base
  arg=$abs
  if [[ $arg =~ [[:space:]] && $arg != *[\"\']* ]]; then
    arg="\"$arg\""
  fi
  send "screenshot $arg"
}

stop() {
  need_session
  local app
  app=$(recorded app) || app="none (exited)"
  stop_session
  echo "stopped: app $app"
}

verb=${1:-}
[ $# -gt 0 ] && shift
case $verb in
  start) start "$@" ;;
  cmd) cmd "$@" ;;
  shot) shot "$@" ;;
  stop) stop ;;
  *) die "usage: ui-session-macos.sh start <scenario> | cmd <command...> | shot <file.png> | stop" ;;
esac
