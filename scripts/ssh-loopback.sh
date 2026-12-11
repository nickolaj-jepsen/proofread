#!/usr/bin/env bash
# A stand-in for `ssh`, for development only: it runs the remote command on this
# machine. A development session has no ssh keys or agent by design, so the app
# reaches "another host" through this script instead (`PROOFREAD_SSH`).
#
# It takes ssh's command line, skips the options (`-o X`, `-oX`, `-T` and the
# like), `--` and the host, and runs the remaining words as one command string
# through the login shell, as sshd does. Like sshd, it passes the shell only a
# home, a path and the shell itself, not the caller's XDG folders.
set -euo pipefail

# ssh's options that take an argument as the next word.
with_argument=bcDEeFIiJLlmOoPpQRSWw
while [ $# -gt 0 ]; do
  case $1 in
    --) shift; break ;;
    -?) [[ $with_argument == *"${1#-}"* ]] && shift; shift ;;
    -*) shift ;;
    *) break ;;
  esac
done
[ $# -gt 0 ] || { echo "ssh-loopback: no host given" >&2; exit 255; }
shift
[ $# -gt 0 ] || { echo "ssh-loopback: no command given" >&2; exit 255; }
shell=${SHELL:-/bin/sh}
exec env -i HOME="$HOME" PATH="$PATH" SHELL="$shell" ${USER:+USER="$USER"} "$shell" -c "$*"
