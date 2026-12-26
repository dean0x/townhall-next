#!/bin/bash
# A launcher that keeps only its three standard files for the real program. It becomes the
# program, or it starts it as a child and waits.
exec 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&- 10>&- 11>&- 12>&- 13>&- 14>&- 15>&- 16>&- 17>&- \
  18>&- 19>&- 20>&- 21>&- 22>&- 23>&- 24>&- 25>&- 26>&- 27>&- 28>&- 29>&- 30>&-
real=$HOME/real/${0##*/}
if [ -e "$HOME/real/as-child" ] && [ "$1" != --version ]; then
  "$real" "$@" <&0 &
  echo $$ >"$HOME/real/launcher"
  wait $!
  exit
fi
exec "$real" "$@"
