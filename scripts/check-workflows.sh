#!/bin/sh
# Check the workflows and the public texts of this repository against its rules.
#
# Use: scripts/check-workflows.sh
# It needs git, and reads the files of its own checkout. The checks read lines, not YAML, so a
# form that they do not know is a fault.
set -eu
unset CDPATH
cd -P -- "$(dirname -- "$0")/.."
faults=0

fault() {
  printf 'check-workflows.sh: %s\n' "$1" >&2
  faults=1
}

# Report each numbered line of the input as a fault of the kind $1 in the file $2.
report() {
  while IFS= read -r line; do
    [ -z "$line" ] || fault "$1: $2:${line%%:*}"
  done
}

# The lines of a file with their numbers, without the lines that are only a comment.
code() {
  grep -n '' -- "$1" | grep -Ev '^[0-9]+:[[:space:]]*#'
}

pinned='(\./\.github/workflows/[A-Za-z0-9_-]+\.yml'
pinned="$pinned|[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)+@[0-9a-f]{40} # v[0-9]+\.[0-9]+\.[0-9]+)"

# GitHub runs this ending too, and the checks below read *.yml only.
for file in .github/workflows/*.yaml; do
  [ ! -e "$file" ] || fault "a workflow ends in .yml, so rename it: $file"
done

for file in .github/workflows/*.yml; do
  report "an action needs a full commit SHA and its version" "$file" <<EOF
$(code "$file" | grep -E "uses[\"']?[[:space:]]*:" |
    grep -Ev "^[0-9]+:[[:space:]]*(- )?uses: $pinned\$")
EOF

  # The rights at the top count for each job that does not name its own.
  top=$(awk '
    /^permissions:/ { inside = 1; print; next }
    inside && /^[^ #]/ { inside = 0 }
    inside && !/^[ \t]*(#.*)?$/ { print }
  ' "$file")
  if [ -z "$top" ] || [ "$top" = "permissions:" ] ||
    printf '%s\n' "$top" |
    grep -Eqvx 'permissions:( \{\}| read-all)?|  [a-z-]+: (read|none)'; then
    fault "the top of a workflow gives read rights only: $file"
  fi

  # A script gets the text of an expression as its own code, so a value of an event can run.
  report "an expression is in a script, so pass it through env" "$file" <<EOF
$(awk '
    inside {
      if ($0 ~ /^[ \t]*$/) next
      match($0, /^ */)
      if (RLENGTH > column) { if (index($0, "${{")) print FNR; next }
      inside = 0
    }
    /[{,][ \t]*["\047]?(run|script)["\047]?[ \t]*:/ { print FNR; next }
    /^ *(- +)?["\047]?(run|script)["\047]?[ \t]*:/ {
      match($0, /^ *(- +)?/)
      column = RLENGTH
      inside = 1
      if (index($0, "${{")) print FNR
    }
  ' "$file")
EOF

  # Only the token that GitHub makes for one run is permitted.
  report "a long-lived token or a secret" "$file" <<EOF
$(code "$file" | tr '[:upper:]' '[:lower:]' |
    sed -E 's/secrets\.github_token([^a-z0-9_]|$)/\1/g' |
    grep -E 'secrets|npm_token|node_auth_token')
$(grep -nE 'gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{22}|npm_[A-Za-z0-9]{36}' "$file")
EOF
done

# The report form of this repository has its address in this one line until the first release.
link='The direct link to the form is https://github.com/dean0x/townhall-next/security/advisories/new.'
grep -qxF -- "$link" SECURITY.md ||
  fault "the line of the report link is gone, so remove its pass from this script: SECURITY.md"

for file in README.md SECURITY.md CLAUDE.md docs/*.md npm/package.json npm/bin/hall; do
  report "an address of the build repository" "$file" <<EOF
$(grep -n -i 'townhall-next' "$file" |
    if [ "$file" = SECURITY.md ]; then grep -vxE "[0-9]+:$link"; else cat; fi)
EOF

  # Take the right install lines out. Each other line that installs a `hall` is a fault.
  report "an install line with another name" "$file" <<EOF
$(sed -E \
    -e 's#npm (install|i) -g @dean0x/townhall(@[0-9A-Za-z.-]+)?([^A-Za-z0-9/_-]|$)#\3#g' \
    -e 's#brew install (-y )?dean0x/tap/townhall([^A-Za-z0-9/_-]|$)#\2#g' \
    -e 's#cargo install --path crates/hall( --locked)?##g' "$file" |
    grep -n -i -E '(npm +(install|i|add)|(yarn|pnpm|bun) +(global +)?add|brew +(re)?install|cargo +install|npx)( +[^`]*)?hall')
EOF
done

# The folder of local tool data has its name in .gitignore only.
folder=$(grep -m 1 -x '\.[a-z]*/' .gitignore) ||
  fault "no line of .gitignore names the folder of local tool data"
for name in ${folder:+"${folder}notes"} .env .env.local node_modules/module package.tgz; do
  git -c core.excludesFile=/dev/null check-ignore --verbose --no-index -- "$name" |
    grep -q '^\.gitignore:[0-9]*:[^!]' || fault "git does not ignore $name"
done

[ "$faults" = 0 ]
