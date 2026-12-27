#!/bin/bash
# A launcher that measures one agent. The agent gets the same arguments, the same three standard
# files and the same process group as without it, and its exit is the exit of this program. One
# case differs: if KILL ends only the agent and not its group, the exit here is 1.
# The folder codex.d next to it has the file real with the path of the program. For each start it
# gets N.pid with the number of the process, and N.memory when the start ended by itself.
set -u
dir=$0.d
IFS= read -r real <"$dir/real" || exit 90
# This question starts no agent.
if [ "$#" = 1 ] && [ "$1" = --version ]; then exec "$real" --version; fi
n=1
until (set -C && echo $$ >"$dir/$n.pid") 2>/dev/null; do
  n=$((n + 1))
  [ "$n" -le 100 ] || exit 90
done
exec /usr/bin/time -l -o "$dir/$n.memory" "$real" "$@"
