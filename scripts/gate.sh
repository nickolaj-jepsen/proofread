#!/usr/bin/env bash
# Run the given steps in order under a machine-wide lock: `scripts/gate.sh 'just check' 'just test'`.
# Each step runs in its own session. `kill <pid>` (the pid in the lock file) and Ctrl+C stop the
# running step and everything it started; whatever a step leaves running is killed when the gate ends.
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Never a shared folder such as /tmp: another user could hold the lock there.
if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
    echo "gate: XDG_RUNTIME_DIR is not set; the gate's lock needs your private runtime folder" >&2
    exit 1
fi
lock="$XDG_RUNTIME_DIR/proofread-gate.lock"
exec 9>>"$lock"
if ! flock -n 9; then
    echo "gate: waiting for the gate held by: $(cat "$lock" 2>/dev/null || echo unknown)" >&2
    flock 9
fi
printf 'pid %s: worktree %s: stop it with: kill %s\n' "$$" "$root" "$$" > "$lock"
echo "gate: lock taken (pid $$)" >&2

child=
reap() {
    [ -n "$child" ] || return 0
    if kill -0 -- "-$child" 2>/dev/null; then
        kill -TERM -- "-$child" 2>/dev/null
        sleep 1
        kill -KILL -- "-$child" 2>/dev/null
    fi
    child=
}
trap 'reap' EXIT
trap 'reap; exit 130' INT
trap 'reap; exit 143' TERM

cd "$root" || exit 1
for step in "$@"; do
    setsid bash -c "$step" &
    child=$!
    wait "$child"
    status=$?
    # The step has ended; the group may still hold processes it left behind.
    reap_pid="$child"
    kill -KILL -- "-$reap_pid" 2>/dev/null
    child=
    if [ "$status" -ne 0 ]; then
        exit "$status"
    fi
done
