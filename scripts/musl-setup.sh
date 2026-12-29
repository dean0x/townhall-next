#!/bin/sh
# Prepare an Ubuntu runner for a static musl build. The build and the tests on musl both use this,
# so they have the same target and the same C compiler for the bundled SQLite.
#
# Use in a workflow: scripts/musl-setup.sh TARGET
set -eu
case ${1-} in
  x86_64-unknown-linux-musl | aarch64-unknown-linux-musl) ;;
  *)
    echo "musl-setup.sh: use: scripts/musl-setup.sh <the musl target of this runner>" >&2
    exit 1
    ;;
esac
if [ -z "${GITHUB_ENV:-}" ]; then
  echo "musl-setup.sh: run it only in a GitHub workflow" >&2
  exit 1
fi
sudo apt-get update
sudo apt-get install --yes --no-install-recommends musl-tools file
rustup target add "$1"
printf 'CC_%s=musl-gcc\n' "$(printf '%s' "$1" | tr - _)" >>"$GITHUB_ENV"
