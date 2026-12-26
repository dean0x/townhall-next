#!/bin/bash
# A stand-in for a small model that runs the commands of its seat to the end of the talk.
# Seat s2 ends after its first answer. Each other one gives up after 10 seconds.
set -u
word=$(sed -n 's/^Run `hall next \([^`]*\)`.*/\1/p')
seat=${word#*-}
seat=${seat%%-*}
card=$(hall next "$word")
while [ "$SECONDS" -lt 10 ]; do
  case $card in *"This talk ended"*) exit ;; esac
  # The lines between RUN and the pass line are one command of the shell.
  run=$(sed -n '/^RUN$/,/^If you can not judge/p' <<<"$card" | sed -e '1d' -e '$d' \
    -e 's/=NUMBER/=7/g' -e 's/ --because ID//' -e 's/OPTION/A/' -e "s/^your .*, at most .*/Text of $seat./")
  if [ -n "$run" ]; then
    echo "$run" >run
    . ./run
    [ "$seat" != s2 ] || exit 0
  fi
  card=$(hall next "$word" --wait)
  sleep 0.1
done
exit 1
