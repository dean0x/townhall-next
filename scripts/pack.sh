#!/bin/sh
# Pack the npm package from four built programs, and compare the pack with npm/files.txt.
#
# Use: scripts/pack.sh PROGRAMS OUTPUT
# PROGRAMS has the program of each system at <system>/hall. OUTPUT gets the packed file.
# It needs npm and jq.
set -eu
unset CDPATH

fail() {
  printf 'pack.sh: %s\n' "$1" >&2
  exit 1
}

[ "$#" = 2 ] || fail "use: scripts/pack.sh <folder of the programs> <folder for the output>"
root=$(cd -P -- "$(dirname -- "$0")/.." && pwd)
programs=$1
systems="darwin-arm64 darwin-x64 linux-arm64 linux-x64"

for system in $systems; do
  [ -f "$programs/$system/hall" ] || fail "no program for $system: put it at $programs/$system/hall"
done
command -v jq >/dev/null || fail "jq is not installed"
command -v npm >/dev/null || fail "npm is not installed"
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"$/\1/p' "$root/Cargo.toml")
[ -n "$version" ] || fail "no version in [workspace.package] of Cargo.toml"
jq empty "$root/npm/package.json" 2>/dev/null || fail "npm/package.json is not JSON"
jq -e '[keys[] | select(. == "scripts" or test("[dD]ependencies$"))] == []' \
  "$root/npm/package.json" >/dev/null || fail "npm/package.json must have no script and no dependency"

mkdir -p -- "$2"
output=$(cd -P -- "$2" && pwd)
stage=$(mktemp -d "${TMPDIR:-/tmp}/hall-pack.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM

package=$stage/package
mkdir "$package" "$stage/packed"
cp -R -- "$root/npm/bin" "$package/bin"
cp -- "$root/README.md" "$root/LICENSE" "$package/"
jq --arg version "$version" '.version = $version' "$root/npm/package.json" >"$package/package.json"
chmod 0644 "$package/README.md" "$package/LICENSE" "$package/package.json"
chmod 0755 "$package/bin/hall"
for system in $systems; do
  mkdir "$package/bin/$system"
  cp -- "$programs/$system/hall" "$package/bin/$system/hall"
  chmod 0755 "$package/bin/$system/hall"
done

# The cache is in the staging folder, so the pack reads and leaves nothing outside it.
if ! (cd -- "$package" && npm_config_cache="$stage/cache" npm pack --json --offline \
  --ignore-scripts --no-update-notifier --pack-destination "$stage/packed") \
  >"$stage/pack.json" 2>"$stage/npm.log"; then
  cat "$stage/npm.log" >&2
  fail "npm pack failed"
fi

# Each line is a mode and a name, as in npm/files.txt. npm gives the mode as a number. npm 10 and
# 11 give an array with the one package, npm 12 an object with it, so `[.[]][0]` finds it in both.
jq -r 'def octal: if . < 8 then tostring else (. / 8 | floor | octal) + (. % 8 | tostring) end;
  [.[]][0].files[] | "0\(.mode | octal) \(.path)"' "$stage/pack.json" | LC_ALL=C sort >"$stage/got"
LC_ALL=C sort -- "$root/npm/files.txt" >"$stage/want"
if ! cmp -s "$stage/want" "$stage/got"; then
  expected=$(LC_ALL=C comm -23 "$stage/want" "$stage/got" | head -n 1)
  packed=$(LC_ALL=C comm -13 "$stage/want" "$stage/got" | head -n 1)
  fail "the pack differs from npm/files.txt: expected '${expected:-no more}', packed '${packed:-no more}'"
fi

file=$(jq -r '[.[]][0].filename' "$stage/pack.json")
mv -- "$stage/packed/$file" "$output/$file"
printf '%s\n' "$output/$file"
