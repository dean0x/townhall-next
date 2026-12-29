#!/bin/sh
# Stand-ins for the tests of the npm launcher. The name of the link selects the part: the
# program of a system, `uname` or `readlink`.
set -eu
case ${0##*/} in
  uname)
    case $1 in
      -s) echo "$SYSTEM" ;;
      -m) echo "$MACHINE" ;;
    esac
    ;;
  readlink)
    # Name the link itself until the count in HOPS is used up, then the file behind it.
    for link; do :; done
    read -r left <"$HOPS"
    if [ "$left" -gt 1 ]; then
      echo "$((left - 1))" >"$HOPS"
      printf '%s\n' "$link"
    else
      printf '%s\n' "$BEHIND"
    fi
    ;;
  hall)
    printf 'program %s\n' "$0"
    printf 'pid %s\n' "$$"
    printf 'CDPATH [%s]\n' "${CDPATH-}"
    for arg; do printf 'arg [%s]\n' "$arg"; done
    exit 7
    ;;
esac
