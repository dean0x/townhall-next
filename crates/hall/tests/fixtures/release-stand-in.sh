#!/bin/sh
# Stand-ins for the tests of a release: `gh`, `npm` and `sleep`, by the name of the link. Each
# call gets a line in $STATE/calls. An answer is a file in $STATE, and a missing file is a tool
# that failed.
set -eu
printf '%s\n' "${0##*/} $*" >>"$STATE/calls"

answer() {
  [ -f "$STATE/$1" ] || {
    echo "stand-in: no answer: $1" >&2
    exit 1
  }
  cat "$STATE/$1"
}

case "${0##*/} $1 ${2-}" in
  'gh api '*)
    case $2 in
      */actions/workflows/ci.yml/runs\?*) answer runs ;;
      */commits/refs/tags/*) answer tag ;;
      */releases\?*) answer releases ;;
      */environments/release)
        answer environment
        # With the file `refused`, the call fails after its text, as gh does for an error.
        [ ! -f "$STATE/refused" ]
        ;;
      *) exit 2 ;;
    esac
    ;;
  'gh attestation verify') answer attested ;;
  'gh release create') answer created ;;
  'gh release download')
    while [ "$1" != --dir ]; do shift; done
    cp "$STATE"/asset/* "$2/"
    ;;
  'npm publish '*) answer published ;;
  'npm view '*)
    case $3 in
      versions) answer versions ;;
      dist.integrity) answer integrity ;;
      version)
        # The count in `later` is the number of calls before the registry shows the version.
        if [ -f "$STATE/later" ]; then
          left=$(cat "$STATE/later")
          if [ "$left" -gt 0 ]; then
            echo "$((left - 1))" >"$STATE/later"
            exit 1
          fi
        fi
        answer version
        ;;
      *) exit 2 ;;
    esac
    ;;
  'sleep '*) ;;
  *) exit 2 ;;
esac
