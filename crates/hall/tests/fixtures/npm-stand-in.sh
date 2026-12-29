#!/bin/sh
# Stand-ins for the tests of the npm package. The name of the link selects the part: the
# program of a system, `uname`, `readlink` or `npm`.
set -eu
case ${0##*/} in
  uname)
    case $1 in
      -s) echo "$SYSTEM" ;;
      -m) echo "$MACHINE" ;;
    esac
    ;;
  npm)
    # Only `npm pack`: make the file in the asked folder, and give the text of PACKED.
    while [ "$1" != --pack-destination ]; do shift; done
    : >"$2/dean0x-townhall-0.0.0.tgz"
    cat "$PACKED"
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
