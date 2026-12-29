#!/bin/sh
# The decisions of a release: what a run may do, what its files are, and what exists already.
#
# Use: scripts/check-release.sh guard
#      scripts/check-release.sh approval
#      scripts/check-release.sh files FOLDER VERSION
#      scripts/check-release.sh release FOLDER VERSION
#      scripts/check-release.sh publish FOLDER VERSION
#      scripts/check-release.sh wait @dean0x/townhall@VERSION
# `guard` prints the version of this commit. `approval` stops if the environment `release` has no
# required reviewer. `files`, `release` and `publish` take the sums of
# the build from SUMS. Only `release` and `publish` write, and only for a pushed tag.
# It needs git, gh, npm, jq, openssl and shasum.
set -eu
unset CDPATH
root=$(cd -P -- "$(dirname -- "$0")/.." && pwd)

repository=dean0x/townhall
package=@dean0x/townhall
number='(0|[1-9][0-9]*)'
stable="$number\.$number\.$number"
version_form="$stable(-rc\.$number)?"
stage=
trap '[ -z "$stage" ] || rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM

note() {
  printf 'check-release.sh: %s\n' "$1" >&2
}

fail() {
  note "$1"
  exit 1
}

# Whether the text $1 is one line of the form $2.
has_form() {
  case $1 in
    *'
'*) return 1 ;;
  esac
  printf '%s\n' "$1" | grep -Eqx -- "$2"
}

# Apply the filter $2 to the one JSON value in $1. The other arguments go to jq. No value, a
# second value, or a result of false or null is a fault.
answer() {
  text=$1
  filter=$2
  shift 2
  printf '%s' "$text" |
    jq -ers "$@" "if length != 1 then error(\"not one value\") else .[0] end | $filter" 2>/dev/null
}

# Each job that goes on from here checks its own right to do so.
guard() {
  event=${GITHUB_EVENT_NAME:-}
  repo=${GITHUB_REPOSITORY:-}
  ref=${GITHUB_REF:-}
  commit=${GITHUB_SHA:-}
  [ "$event" = push ] || [ "$event" = workflow_dispatch ] ||
    fail "only a pushed tag and a run by hand are known, not the event '$event'"
  has_form "$repo" '[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+' || fail "GITHUB_REPOSITORY names no repository"
  has_form "$commit" '[0-9a-f]{40}' || fail "GITHUB_SHA names no commit"
  [ "$(git -C "$root" rev-parse HEAD)" = "$commit" ] ||
    fail "the checkout is not the commit of this run"
  version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"$/\1/p' "$root/Cargo.toml")
  has_form "$version" "$version_form" ||
    fail "Cargo.toml has no version of the form X.Y.Z or X.Y.Z-rc.N in [workspace.package]"

  if [ "$event" = push ]; then
    [ "$repo" = "$repository" ] || fail "releases are made in $repository only, not in $repo"
    has_form "$ref" "refs/tags/v$stable" || fail "a release needs a tag of the form vX.Y.Z"
    [ "$ref" = "refs/tags/v$version" ] ||
      fail "the tag is ${ref#refs/tags/}, and Cargo.toml has version $version"
  else
    note "a run by hand, so not checked: the repository, the tag, the attestation, the GitHub release and the version on npm. Nothing is published."
  fi

  git -C "$root" merge-base --is-ancestor "$commit" refs/remotes/origin/main || case $? in
    1) fail "not a commit of main: merge it, and tag the commit on main" ;;
    *) fail "git could not compare this commit with main" ;;
  esac

  listed=$(gh api "repos/$repo/actions/workflows/ci.yml/runs?head_sha=$commit&branch=main&event=push&per_page=100") ||
    fail "gh could not list the runs of ci"
  # The answer is filtered here too, so only a run of this commit on main can count.
  state=$(answer "$listed" '.workflow_runs
    | if type != "array" then error("no list") else . end
    | [.[] | select(.head_sha == $commit and .head_branch == "main" and .event == "push")]
    | if length == 0 then "absent"
      elif all(.status == "completed" and .conclusion == "success") then "green"
      else "other" end' --arg commit "$commit") ||
    fail "gh gave an answer that is not a list of runs"
  case $state in
    green) ;;
    absent) fail "no run of ci for this commit on main: wait for ci, then run this job again" ;;
    *) fail "ci of this commit on main is not green: a run failed, or is not done" ;;
  esac
  printf '%s\n' "$version"
}

# GitHub makes an environment that a job names and that is absent, with no rule. Then `release`
# and `publish` would write with no approval. The token of the run needs `actions: read`.
approval() {
  settings="in Settings > Environments of $repository, then start this job again"
  found=$(gh api "repos/$repository/environments/release") ||
    fail "gh could not read the environment release: if it is absent, make it with a required reviewer $settings"
  state=$(answer "$found" '.protection_rules
    | if type == "array" and all(.[]; .type | type == "string") then . else error("no list") end
    | [.[] | select(.type == "required_reviewers") | .reviewers
      | if type == "array" then .[] else error("no list") end]
    | if length > 0 then "set" else "none" end') ||
    fail "gh gave an answer that is not an environment: check the environment release and its required reviewer $settings"
  [ "$state" = set ] || fail "the environment release has no required reviewer: add one $settings"
}

# The folder has exactly the release files, with the bytes that the build summed.
files() {
  version=$2
  has_form "$version" "$version_form" || fail "not a version: $version"
  folder=$(cd -P -- "$1" && pwd) || fail "no folder of release files: $1"
  summed="dean0x-townhall-$version.tgz
hall-$version-aarch64-apple-darwin.tar.gz
hall-$version-aarch64-unknown-linux-musl.tar.gz
hall-$version-x86_64-apple-darwin.tar.gz
hall-$version-x86_64-unknown-linux-musl.tar.gz"
  names="SHA256SUMS
$summed"
  [ "$(ls -A -- "$folder" | LC_ALL=C sort)" = "$(printf '%s\n' "$names" | LC_ALL=C sort)" ] ||
    fail "the folder does not hold exactly the release files of $version"
  for name in $names; do
    [ -f "$folder/$name" ] && [ ! -L "$folder/$name" ] || fail "not a plain file: $name"
  done

  # The sums from the output of the build job did not travel with the files.
  [ -n "${SUMS:-}" ] || fail "SUMS is empty: give it the output 'sums' of the job build"
  printf '%s\n' "$SUMS" | cmp -s - "$folder/SHA256SUMS" ||
    fail "SHA256SUMS is not the sums of the build"
  [ "$(printf '%s\n' "$SUMS" | grep -c '')" -eq 5 ] || fail "the sums of the build are not 5 lines"
  for name in $summed; do
    line=$(cd -- "$folder" && shasum -a 256 -- "$name")
    printf '%s\n' "$SUMS" | grep -Fxq -- "$line" || fail "$name changed after the build"
  done
}

# All that is checked before a write.
before_a_write() {
  has_form "$2" "$stable" || fail "a release has a version of the form X.Y.Z, not $2"
  files "$1" "$2"
  [ "${GITHUB_EVENT_NAME:-}" = push ] && [ "${GITHUB_REPOSITORY:-}" = "$repository" ] &&
    [ "${GITHUB_REF:-}" = "refs/tags/v$version" ] ||
    fail "only the pushed tag v$version in $repository may write"

  # A job can wait days for its approval, and a tag can move in that time.
  tagged=$(gh api "repos/$repository/commits/refs/tags/v$version") ||
    fail "gh could not read the tag v$version"
  tagged=$(answer "$tagged" '.sha | strings') || fail "gh gave an answer that is not a commit"
  [ "$tagged" = "${GITHUB_SHA:-}" ] ||
    fail "the tag v$version does not name the commit of this run"

  for name in $summed; do
    gh attestation verify "$folder/$name" --repo "$repository" \
      --signer-workflow "$repository/.github/workflows/release.yml" \
      --source-ref "refs/tags/v$version" --source-digest "$GITHUB_SHA" \
      --deny-self-hosted-runners >/dev/null ||
      fail "no attestation of this release for $name"
  done
}

# Make the GitHub release, or accept the present one with equal bytes. Nothing is replaced.
release() {
  before_a_write "$1" "$2"
  # The list also has drafts. Only an answer without the tag means that there is no release.
  listed=$(gh api "repos/$repository/releases?per_page=100") ||
    fail "gh could not list the releases"
  found=$(answer "$listed" 'if type == "array" and all(.[]; .tag_name | type == "string")
    then [.[] | select(.tag_name == $tag)] else error("no list") end' --arg tag "v$version") ||
    fail "gh gave an answer that is not a list of releases"
  count=$(answer "$found" length)

  case $count in
    0)
      for name in $names; do
        set -- "$@" "$folder/$name"
      done
      shift 2
      gh release create "v$version" --repo "$repository" --verify-tag --title "v$version" \
        --notes "Install: npm install -g $package@$version
Check a file of this release: gh attestation verify FILE -R $repository" "$@" ||
        fail "gh could not make the release: look for a draft of v$version on GitHub and remove it, then start this job again"
      ;;
    1)
      answer "$found" '.[0].draft == false' >/dev/null ||
        fail "the release v$version is not published: remove it on GitHub, then start this job again"
      want=$(printf '%s\n' "$names" | LC_ALL=C sort | paste -s -d ' ' -)
      got=$(answer "$found" '.[0].assets | map(.name) | sort | join(" ")') || got=
      other="the release v$version has other files or other bytes: nothing is replaced, so ask the owner"
      [ "$got" = "$want" ] || fail "$other"
      stage=$(mktemp -d "${TMPDIR:-/tmp}/hall-release.XXXXXX")
      gh release download "v$version" --repo "$repository" --dir "$stage" ||
        fail "gh could not download the release v$version"
      for name in $names; do
        cmp -s -- "$folder/$name" "$stage/$name" || fail "$other"
      done
      note "the release v$version exists with equal bytes, so nothing is made"
      ;;
    *) fail "there are $count releases of v$version: keep one, then start this job again" ;;
  esac
}

# Publish the packed file, or accept the present version with equal bytes.
publish() {
  before_a_write "$1" "$2"
  file=$folder/dean0x-townhall-$version.tgz
  # The list of versions says that a version is absent. A failed call never says it.
  listed=$(npm view "$package" versions --json --prefer-online) ||
    fail "npm did not list the versions of $package"
  state=$(answer "$listed" 'if type == "string" then [.] else . end
    | if type == "array" and length > 0 and all(type == "string")
      then (if index($version) then "present" else "absent" end)
      else error("no list") end' --arg version "$version") ||
    fail "npm gave an answer that is not a list of versions"

  if [ "$state" = absent ]; then
    npm publish "$file" --access public ||
      fail "npm publish failed: read the error of npm, then start only the job publish again"
    return
  fi
  got=$(npm view "$package@$version" dist.integrity --json --prefer-online) ||
    fail "npm did not give the sum of $package@$version"
  got=$(answer "$got" 'strings | select(startswith("sha512-"))') ||
    fail "npm gave an answer that is not a sha512 sum"
  [ "$got" = "sha512-$(openssl dgst -sha512 -binary "$file" | openssl base64 -A)" ] ||
    fail "npm has $package@$version with other bytes: deprecate it, and release the next version"
  note "npm has $package@$version with equal bytes, so nothing is published"
}

# Wait until the registry shows a published version: at most 30 tries, 10 seconds apart.
wait_for_npm() {
  has_form "$1" "$package@$version_form" || fail "use: scripts/check-release.sh wait $package@VERSION"
  version=${1##*@}
  tries=1
  while :; do
    # A registry that does not have the version yet fails, or answers with nothing.
    if got=$(npm view "$1" version --json --prefer-online); then
      case $got in
        "\"$version\"") return ;;
        '') ;;
        *) fail "npm gave an answer that is not the version $version" ;;
      esac
    fi
    [ "$tries" -lt 30 ] || fail "npm does not show $1 after 30 tries: start this job again later"
    tries=$((tries + 1))
    sleep 10
  done
}

case "${1:-} $#" in
  'guard 1') guard ;;
  'approval 1') approval ;;
  'files 3') files "$2" "$3" ;;
  'release 3') release "$2" "$3" ;;
  'publish 3') publish "$2" "$3" ;;
  'wait 2') wait_for_npm "$2" ;;
  *) fail "use: scripts/check-release.sh guard | approval | files|release|publish FOLDER VERSION | wait $package@VERSION" ;;
esac
