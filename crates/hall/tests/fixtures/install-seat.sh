#!/bin/bash
# The stand-in for claude in the check of the installed package. It passes the sign-in check of
# `hall ask`. While $HOME/stub/hold exists, it names itself and waits for $HOME/stub/go, at most one
# minute. Then quick-seat.sh answers.
set -u
case $* in
  --version) echo '2.1.301 (Claude Code)'; exit ;;
  "auth status") echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit ;;
esac
if [ -e "$HOME/stub/hold" ]; then
  : >"$HOME/stub/$$.ready"
  waited=0
  until [ -e "$HOME/stub/go" ]; do
    waited=$((waited + 1))
    [ "$waited" -le 600 ] || exit 91
    sleep 0.1
  done
fi
# This script runs through a link, and quick-seat.sh is beside the script itself.
exec "$(dirname -- "$(readlink -- "$0")")/quick-seat.sh"
