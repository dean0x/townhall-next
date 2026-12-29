#!/bin/sh
# Install the npm package of hall into a folder of its own, and use it with stand-ins for the agents.
#
# Use: scripts/check-install.sh PACKAGE
# PACKAGE is a packed file, or @dean0x/townhall@VERSION. It needs npm, jq and script. It changes
# nothing outside the folder that it makes in /tmp, and it starts no real agent.
set -eu
unset CDPATH
umask 022

say() {
  printf 'check-install.sh: %s\n' "$1" >&2
}

fail() {
  say "$1"
  exit 1
}

use="use: scripts/check-install.sh <packed file, or @dean0x/townhall@VERSION>"
[ "$#" = 1 ] || fail "$use"
root=$(cd -P -- "$(dirname -- "$0")/.." && pwd)
case $1 in
  *.tgz)
    [ -f "$1" ] || fail "no such packed file: $1"
    package=$(cd -P -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")
    version=
    ;;
  *)
    # One line of exactly this form, so nothing else reaches npm.
    form='@dean0x/townhall@[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?'
    [ "$(printf '%s\n' "$1" | grep -Ex "$form")" = "$1" ] || fail "$use"
    package=$1
    version=${1##*@}
    ;;
esac

# A program of these names in a system folder would be found in place of a stand-in.
for name in claude codex; do
  for system_folder in /usr/bin /bin; do
    [ ! -e "$system_folder/$name" ] ||
      fail "$system_folder/$name exists, so this check does not run here"
  done
done
command -v npm >/dev/null || fail "npm is not installed"
command -v jq >/dev/null || fail "jq is not installed"
system=$(uname -s)
case "$system $(uname -m)" in
  "Darwin arm64") host=darwin-arm64 ;;
  "Darwin x86_64") host=darwin-x64 ;;
  "Linux aarch64" | "Linux arm64") host=linux-arm64 ;;
  "Linux x86_64") host=linux-x64 ;;
  *) fail "the package has no program for this system" ;;
esac
[ -n "$version" ] || version=$(tar -xOzf "$package" package/package.json | jq -r .version)

# The path is short, because the path of a socket has a limit.
scratch=$(mktemp -d /tmp/hall-check.XXXXXX)
scratch=$(cd -P -- "$scratch" && pwd)
: >"$scratch/made-by-check-install"

# Remove a folder only if it is in the folder that this script made.
remove() {
  case $1 in
    "$scratch" | "$scratch"/*)
      if [ -f "$scratch/made-by-check-install" ]; then
        rm -rf -- "$1"
        return
      fi
      ;;
  esac
  say "not removed, this script did not make it: $1"
  return 1
}

# The processes whose command line names that folder, so only this script can have started them.
ours() {
  ps -ww -A -o pid=,args= | SCRATCH="$scratch/" awk 'index($0, ENVIRON["SCRATCH"]) { print $1 }'
}

clean() {
  status=$?
  if [ "$status" != 0 ]; then
    for log in "$scratch"/*.log; do
      [ ! -f "$log" ] || { say "the end of ${log##*/}:" && tail -n 30 "$log" >&2; }
    done
  fi
  for pid in $(ours); do
    kill "$pid" 2>/dev/null || :
  done
  remove "$scratch"
}
trap clean EXIT
trap 'exit 1' HUP INT TERM

! remove "$scratch-other" 2>/dev/null || fail "the guard of the removal does not work"

# Wait at most $1 seconds until the command after it succeeds.
within() {
  end=$(($(date +%s) + $1))
  shift
  until "$@"; do
    [ "$(date +%s)" -le "$end" ] || return 1
    sleep 0.1
  done
}

home=$scratch/home
stubs=$scratch/stubs
prefix="$scratch/a prefix with spaces"
installed="$prefix/lib/node_modules/@dean0x/townhall"
launcher="$prefix/bin/hall"
clean_path=/usr/bin:/bin
with_stubs="$stubs:$prefix/bin:$clean_path"
mkdir -p "$home/stub" "$stubs" "$scratch/tmp" "$scratch/npm"
ln -s "$root/crates/hall/tests/fixtures/install-seat.sh" "$stubs/claude"

# Run a command with these variables only, so it reaches no real home and no real agent.
isolated() {
  path=$1
  shift
  env -i HOME="$home" PATH="$path" TMPDIR="$scratch/tmp" SHELL=/bin/sh "$@"
}

# npm keeps the PATH of the caller, which has its Node. Its home and its cache are new.
npm_global() {
  env -i HOME="$scratch/npm" PATH="$PATH" TMPDIR="$scratch/tmp" \
    npm_config_cache="$scratch/npm/cache" npm "$@" --global --no-fund --no-audit \
    --no-update-notifier </dev/null >"$scratch/npm.log" 2>&1 || fail "npm $1 failed"
  ! grep -Ei '^npm (warn|error)' "$scratch/npm.log" >&2 || fail "npm $1 gave a warning"
}

expect_version() {
  shown=$(isolated "$clean_path" "$1" --version) || fail "$1 did not start"
  [ "$shown" = "hall $2" ] || fail "$1 shows '$shown', not 'hall $2'"
}

mode_of() {
  if [ "$system" = Darwin ]; then
    stat -f %Lp "$1"
  else
    stat -c %a "$1"
  fi
}

npm_global install --prefix "$prefix" "$package"

(cd -- "$installed" && find . -type f | sed 's|^\./||' |
  while IFS= read -r name; do printf '0%s %s\n' "$(mode_of "$name")" "$name"; done) |
  LC_ALL=C sort >"$scratch/got"
LC_ALL=C sort -- "$root/npm/files.txt" >"$scratch/want"
diff "$scratch/want" "$scratch/got" >&2 ||
  fail "the installed files or their modes differ from npm/files.txt"
if [ "$host" = darwin-arm64 ]; then
  codesign --verify --strict "$installed/bin/$host/hall" ||
    fail "the signature of the program is not valid"
fi
expect_version "$launcher" "$version"

# A version manager reaches the prefix through a link to a folder, and hall through a shim.
manager="$scratch/version manager"
mkdir -p "$manager/shims"
ln -s "$prefix" "$manager/current"
ln -s ../current/bin/hall "$manager/shims/hall"
ln -s "$manager/shims/hall" "$scratch/a link"
for link in "$manager/current/bin/hall" "$manager/shims/hall" "$scratch/a link"; do
  expect_version "$link" "$version"
done

# With CDPATH, `cd` also looks for a relative folder in another place.
relative="a prefix with spaces/lib/node_modules/@dean0x/townhall/bin"
mkdir -p "$scratch/decoy/$relative"
shown=$(cd -- "$scratch" &&
  isolated "$clean_path" CDPATH="$scratch/decoy" "$relative/hall" --version) ||
  fail "hall did not start with CDPATH set"
[ "$shown" = "hall $version" ] || fail "hall shows '$shown' with CDPATH set"

npm_global install --prefix "$scratch/a prefix with no scripts" "$package" --ignore-scripts
expect_version "$scratch/a prefix with no scripts/bin/hall" "$version"

# The system refuses a loop of links before the launcher runs, with its own line.
ln -s loop-b "$scratch/loop-a"
ln -s loop-a "$scratch/loop-b"
status=0
shown=$(isolated "$clean_path" "$scratch/loop-a" --version 2>&1) || status=$?
[ "$status" != 0 ] && [ "$(printf '%s\n' "$shown" | wc -l)" -eq 1 ] ||
  fail "a loop of links gave the exit code $status and: $shown"

mkdir "$scratch/other-system"
printf '#!/bin/sh\necho Unknown\n' >"$scratch/other-system/uname"
chmod 0755 "$scratch/other-system/uname"
status=0
shown=$(isolated "$scratch/other-system:$clean_path" "$launcher" --version 2>&1) || status=$?
unknown="hall: no program for this system (Unknown Unknown). Build hall from its source: https://github.com/dean0x/townhall"
[ "$status" = 1 ] && [ "$shown" = "$unknown" ] ||
  fail "an unknown system gave the exit code $status and: $shown"

# hall chooses the agents only for a person, so this runs it at a pseudo terminal. The first
# argument is the PATH. No other argument can have a quote.
at_terminal() {
  path=$1
  shift
  if [ "$system" = Darwin ]; then
    isolated "$path" script -qe /dev/null "$launcher" "$@" </dev/null
  else
    line='"$HALL"'
    for argument; do
      line="$line '$argument'"
    done
    isolated "$path" HALL="$launcher" script -qec "$line" /dev/null </dev/null
  fi
}

status=0
at_terminal "$prefix/bin:$clean_path" ask "Which day is best for the release?" \
  >"$scratch/nothing-ready.log" 2>&1 || status=$?
[ "$status" = 2 ] || fail "with no agent program, ask gave the exit code $status"
for name in claude codex; do
  grep -q "$name: not found in PATH" "$scratch/nothing-ready.log" ||
    fail "with no agent program, ask did not name $name"
done

at_terminal "$with_stubs" ask "Where should the team keep its design notes?" \
  >"$scratch/ask.log" 2>&1 || fail "ask did not end well"
grep -q 'Details: hall result ' "$scratch/ask.log" || fail "ask gave no result"

# Ask with stand-ins that wait, and return when five of them hold. `$!` is hall itself, because env
# and the launcher run it in their own process.
ask_and_hold() {
  remove "$home/stub"
  mkdir "$home/stub"
  : >"$home/stub/hold"
  env -i HOME="$home" PATH="$with_stubs" TMPDIR="$scratch/tmp" SHELL=/bin/sh \
    "$launcher" ask "$1" --claude default=5 </dev/null >"$scratch/$2" 2>&1 &
  asked=$!
  within 15 five_hold || fail "the stand-ins did not start"
}

five_hold() {
  [ "$(find "$home/stub" -name '*.ready' | wc -l)" -ge 5 ]
}

# True if no process of these numbers runs.
ended() {
  for pid; do
    case $(ps -o stat= -p "$pid") in
      "" | Z*) ;;
      *) return 1 ;;
    esac
  done
}

ask_and_hold "Which tool should the team use for its builds?" signal.log
program=$installed/bin/$host/hall
if [ "$system" = Darwin ]; then
  running=$(ps -ww -o comm= -p "$asked")
else
  running=$(readlink "/proc/$asked/exe")
fi
[ "$running" = "$program" ] || fail "after the start the process is $running, not $program"
standins=$(find "$home/stub" -name '*.ready' | sed 's|.*/||; s|\.ready$||')
kill -TERM "$asked"
# shellcheck disable=SC2086
within 10 ended "$asked" $standins || fail "a signal did not end hall and its agents in 10 s"
wait "$asked" || :

# A second package of the same shape for the update. Its programs only name their new version.
newer=$scratch/newer
mkdir -p "$newer/source/scripts"
cp -R "$root/npm" "$newer/source/npm"
cp "$root/README.md" "$root/LICENSE" "$newer/source/"
cp "$root/scripts/pack.sh" "$newer/source/scripts/"
printf '[workspace.package]\nversion = "999.0.0"\n' >"$newer/source/Cargo.toml"
for name in darwin-arm64 darwin-x64 linux-arm64 linux-x64; do
  mkdir -p "$newer/programs/$name"
  printf '#!/bin/sh\necho "hall 999.0.0"\n' >"$newer/programs/$name/hall"
done
update=$(HOME="$scratch/npm" TMPDIR="$scratch/tmp" sh "$newer/source/scripts/pack.sh" \
  "$newer/programs" "$newer/out")

ask_and_hold "Which hour is best for the weekly meeting?" update.log
npm_global install --prefix "$prefix" "$update"
expect_version "$launcher" 999.0.0
: >"$home/stub/go"
within 60 ended "$asked" || fail "the talk did not end after the update"
wait "$asked" || fail "the talk failed after the update"
grep -q ': ANSWERED\.' "$scratch/update.log" || fail "the talk has no result after the update"

# The guide updates with the install command, and removes with a stop, an uninstall and one folder.
npm_global install --prefix "$prefix" "$package"
expect_version "$launcher" "$version"
[ -n "$(ours)" ] || fail "no process of hall runs, so a stop would prove nothing"
at_terminal "$with_stubs" serve --stop >"$scratch/stop.log" 2>&1 || fail "serve --stop failed"
npm_global uninstall --prefix "$prefix" @dean0x/townhall
[ -d "$home/.hall" ] || fail "hall did not keep its talks in .hall of the home"
remove "$home/.hall"
nothing_left() {
  [ -z "$(ours)" ] && [ ! -e "$launcher" ] && [ ! -L "$launcher" ] && [ ! -e "$installed" ] &&
    [ ! -e "$home/.hall" ]
}
within 10 nothing_left || fail "after the removal, a process, the program or the home is left"

printf 'check-install.sh: each check passed for %s %s\n' "$host" "$version"
