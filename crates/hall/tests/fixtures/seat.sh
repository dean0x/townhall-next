#!/bin/bash
# A stand-in for claude and codex. It records its start and answers as the test says.
# The folder $HOME/stub has the version and the modes: for one start of a seat (s1.2),
# for one seat (s1), or for all (all). With no mode it gives a right answer.
set -u
stub=$HOME/stub
name=${0##*/}

# Take the next free number for a name. The shell itself makes the claim file and fails when the
# file exists, so two agents never share a number.
claim() {
  n=1
  until (set -C && : >"$stub/$1-$n.claim") 2>/dev/null; do
    n=$((n + 1))
    [ "$n" -le 200 ] || exit 90
  done
  mkdir "$stub/$1-$n" || exit 90
}

wait_for() {
  i=0
  until [ -e "$stub/$1" ]; do
    i=$((i + 1))
    [ "$i" -le 400 ] || exit 91
    sleep 0.05
  done
}

# The sign-in check of `hall ask` finds both programs ready. Its calls are no starts.
case "$name $*" in
  "claude --version") echo '2.1.301 (Claude Code)'; exit ;;
  "claude auth status") echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit ;;
  "codex login status") exit ;;
esac

if [ "$#" = 1 ] && [ "$1" = --version ]; then
  # The file slow has the number of calls that do not wait.
  if [ -e "$stub/slow" ]; then
    read -r quick <"$stub/slow"
    claim version
    if [ "$n" -gt "$quick" ]; then
      : >"$stub/version-$n/ready"
      wait_for version-go
    fi
  fi
  # With the file once, only the first call gives a version.
  if [ -e "$stub/once" ]; then cat "$stub/version" && rm "$stub/version"; exit; fi
  # A work folder can select its own version, as with a version manager.
  if [ -e codex.version ]; then cat codex.version; else cat "$stub/version"; fi
  exit
fi

claim start
here=$stub/start-$n
echo $$ >"$here/pid"
printf '%s\n' "$name" "$@" >"$here/args"
env | sed 's/=.*//' | sort >"$here/env"
pwd -P >"$here/folder"
ulimit -S -n >"$here/files"
cat >"$here/card"
seat=$(sed -n 's/^You are seat \(s[0-9]*\).*/\1/p' "$here/card" | head -n 1)
seat=${seat:-check}
echo "$seat" >"$here/seat"
claim "$seat"
k=$n

mode=auto
rest=
for file in "$stub/$seat.$k" "$stub/$seat" "$stub/all"; do
  if [ -e "$file" ]; then
    read -r mode <"$file"
    rest=$(tail -n +2 "$file")
    break
  fi
done

# Print an answer. The text has the escapes of JSON.
give() {
  if [ "$name" = claude ]; then
    printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","usage":{"input_tokens":100,"output_tokens":20},"total_cost_usd":0.25}\n' "$1"
  else
    echo '{"type":"thread.started","thread_id":"stub"}'
    echo '{"type":"turn.started"}'
    printf '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"%s"}}\n' "$1"
    echo '{"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":600,"output_tokens":50}}'
  fi
}

right() {
  score=$(grep '^score ' "$here/card" | head -n 1 | sed 's/=NUMBER/=7/g; s/ --because ID//')
  if [ "$seat" = check ]; then
    give 'web: none\napp: none\nagent: refused\nnetwork: refused'
  elif [ -n "$score" ]; then
    give "$score"'\nStub reason of '"$seat"'.'
  elif grep -q '^fact$' "$here/card"; then
    give 'fact\nStub fact of '"$seat"'.'
  else
    give pass
  fi
}

hold() {
  : >"$here/ready"
  wait_for go
}

case $mode in
  auto) right ;;
  text) give "$rest" ;;
  answer)
    # One answer for each target on the card.
    all=
    for target in $(sed -n 's/^answer --to \(e[0-9]*\)$/\1/p' "$here/card"); do
      all="$all${all:+\\n---\\n}answer --to $target\\n$rest"
    done
    give "$all"
    ;;
  raw) printf '%s\n' "$rest"; hold ;;
  before) printf '%s\n' "$rest"; right ;;
  fail) printf '%s\n' "$rest" >&2; exit 3 ;;
  hold) hold; right ;;
  # Wait for a file that only this agent waits for.
  on) wait_for "$rest"; right ;;
  child)
    sleep 30 &
    echo $! >"$here/child"
    hold
    ;;
  stray)
    # This child leaves the group and keeps only the error output. Other shells need a terminal
    # for set -m.
    set -m
    sleep 30 >/dev/null </dev/null &
    echo $! >"$here/child"
    give 'A wrong form.'
    ;;
  open)
    # This child leaves the group and keeps only the answer output.
    set -m
    sleep 30 2>/dev/null </dev/null &
    echo $! >"$here/child"
    right
    ;;
  late) hold; give "$rest" ;;
  update) printf '%s\n' "$rest" >"$stub/version"; right ;;
  bare)
    # Close the error output, and with it the lock of the seat, and live on.
    : >"$here/ready"
    wait_for bare
    exec 2>/dev/null
    : >"$here/bare"
    wait_for go
    ;;
  errors)
    sleep 30 &
    echo $! >"$here/child"
    : >"$here/ready"
    i=0
    while [ "$i" -le 400 ]; do
      i=$((i + 1))
      echo '{"type":"error","message":"Reconnecting."}'
      sleep 0.05
    done
    ;;
  connect)
    # With a text, the program also fails after the call.
    port=$(sed -n 's/.*127\.0\.0\.1:\([0-9]*\).*/\1/p' "$here/card")
    curl --silent --max-time 1 "http://127.0.0.1:$port/" >/dev/null
    [ -z "$rest" ] || { printf '%s\n' "$rest" >&2; exit 3; }
    right
    ;;
  *) exit 92 ;;
esac
