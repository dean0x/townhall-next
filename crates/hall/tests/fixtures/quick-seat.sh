#!/bin/bash
# A quick stand-in for an agent program in a large talk. It names its folder by its process id, so
# it needs no search for a free number. It works 0.2 seconds and answers with as many texts as the
# step permits.
set -u
mkdir "$HOME/stub/$$" || exit 90
sleep 0.2 </dev/null >/dev/null 2>&1 &

# The seat, and then the answer form of the card.
lines=$(sed -n -e 's/^You are seat \(s[0-9]*\).*/\1/p' -e '/^Your last message is your answer/,$p')
seat=${lines%%$'\n'*}
id=${lines#*$'\n'ID is *for example }
id=${id%%[!e0-9]*}

# Add one text, with its first line. The text has the escapes of JSON.
answer=
add() {
  text="$seat read page $2 of the plan of the house two times. Source: the shelf in the hall."
  answer="$answer${answer:+\\n---\\n}$1\\n$text $text $text"
}

while IFS= read -r line; do
  line=${line/ID/$id}
  line=${line/OPTION/A}
  case $line in
    fact) for n in 1 2 3; do add "$line" $n; done ;;
    option) add "$line" 1 ;;
    objection\ *) for n in 1 2; do add "$line" $n; done ;;
    answer\ *) add "$line" 1 ;;
    score\ *)
      line=${line/A=NUMBER/A=9}
      add "${line//NUMBER/3}" 1
      ;;
  esac
done <<<"$lines"
[ -n "$answer" ] || exit 92

wait
printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","usage":{"input_tokens":100,"output_tokens":20},"total_cost_usd":0.25}\n' "$answer"
