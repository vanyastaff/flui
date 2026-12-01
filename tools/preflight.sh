#!/usr/bin/env bash
# The preflight of a change: the three questions of AGENTS.md "Before each push" that a command
# answers better than its author. It prints, as Markdown for the pull request's `## Preflight`:
#
#   - each name the change removed or renamed that a document or a comment still names (item 13);
#   - each expectation the change edits: a snapshot, a `*.stderr`, a perf baseline, the size
#     budget, an exemption, a new `#[ignore]`, fewer tests in a file (item 14);
#   - each mutant of the change's own lines that survived or that no test reached (item 10), from a
#     cargo-gamma run in a worktree of its own, as docs/testing.md "A change's own lines" sets out.
#
# It reads the commit, never the working tree, and decides nothing: the author answers each line
# under `## Preflight` in the pull request (docs/testing.md, "A change's own lines").
#
#   tools/preflight.sh                       the change against its merge base with origin/main
#   tools/preflight.sh --since <commit>      a fix: names and expectations from <commit> on; the
#                                            mutation run still covers the whole change, which is
#                                            the diff review-before-merge checks its report against
#   tools/preflight.sh --test-package <crate>  a crate whose tests judge the mutants beside the crates
#                                            that own the lines (repeat it); without one, flui-testing
#                                            and flui-widgets, whose tests reach most of the framework
#   tools/preflight.sh --no-mutants          no mutation run (a change with no `src/` Rust has none)
set -euo pipefail

since=''
no_mutants=0
test_packages=()
default_test_packages=(--test-package flui-testing --test-package flui-widgets)
while [ $# -gt 0 ]; do
  case "$1" in
    --since) since="${2:?--since needs a commit}"; shift 2 ;;
    --test-package) test_packages+=(--test-package "${2:?--test-package needs a crate}"); shift 2 ;;
    --no-mutants) no_mutants=1; shift ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "preflight: unknown argument $1" >&2; exit 2 ;;
  esac
done

root=$(git rev-parse --show-toplevel)
cd "$root"
head=$(git rev-parse HEAD)
if ! git fetch -q origin main; then
  echo "preflight: git fetch origin main failed; the merge base is taken from the local origin/main" >&2
fi
merge_base=$(git merge-base "$head" origin/main)
if [ -n "$since" ]; then
  base=$(git rev-parse --verify "$since^{commit}")
  git merge-base --is-ancestor "$base" "$head" \
    || { echo "preflight: $since is not an ancestor of HEAD (a rebase since the earlier read); run without --since" >&2; exit 2; }
  # After a merge of main, since..HEAD also holds main's own removals and expectation edits.
  [ "$(git merge-base "$base" origin/main)" = "$merge_base" ] \
    || { echo "preflight: the branch took main's commits after $since; run without --since" >&2; exit 2; }
  base_says="the earlier read at \`${base:0:12}\`"
else
  base=$merge_base
  base_says="its merge base with origin/main, \`${base:0:12}\`"
fi
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "preflight: the working tree has uncommitted edits; the preflight reads HEAD without them" >&2
fi

# `git grep` at a commit prints `<commit>:<path>:<line>:<text>`; keep `path:line` and a short text.
at_head() { sed -e "s/^$head://" -e "s/\`//g" -e 's/^\([^:]*:[0-9]*\):[[:space:]]*\(.\{0,120\}\).*/`\1` \2/'; }

item='(pub(\([^)]*\))?[[:space:]]+)?((async|const|unsafe|extern "[^"]*")[[:space:]]+)*(fn|struct|enum|union|trait|type|const|static|mod|macro_rules!)[[:space:]]+[A-Za-z_][A-Za-z0-9_]*'
items_on() { # the names of the items the diff's lines starting with $1 declare
  git diff -U0 --no-color "$base" "$head" -- '*.rs' \
    | grep -vE '^(\+\+\+|---) ' | grep -E "^\\$1" | cut -c2- \
    | grep -oE "^[[:space:]]*$item" | awk '{ print $NF }' | sort -u || true
}
features_at() { # the features a manifest declares at a commit
  git show "$1:$2" 2>/dev/null | sed -n '/^\[features\]/,/^\[/p' | grep -oE '^[A-Za-z0-9_-]+' | sort -u || true
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

items_on - > "$tmp/minus"
items_on + > "$tmp/plus"
: > "$tmp/gone"
for name in $(comm -23 "$tmp/minus" "$tmp/plus"); do
  # A name still declared somewhere else at the head moved or belongs to another item.
  git grep -qwE "(fn|struct|enum|union|trait|type|const|static|mod|macro_rules!)[[:space:]]+$name" "$head" -- '*.rs' \
    || echo "$name item" >> "$tmp/gone"
done
while IFS= read -r manifest; do
  for name in $(comm -23 <(features_at "$base" "$manifest") <(features_at "$head" "$manifest")); do
    echo "$name feature of \`$manifest\`" >> "$tmp/gone"
  done
  if ! git cat-file -e "$head:$manifest" 2>/dev/null; then
    package=$(git show "$base:$manifest" | sed -n '/^\[package\]/,/^\[/p' | sed -n 's/^name[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p')
    [ -n "$package" ] && echo "$package crate" >> "$tmp/gone"
  fi
done < <(git diff --name-only "$base" "$head" -- '*Cargo.toml')

# The report goes to the terminal and to a file beside the checkout, which review-before-merge
# takes as its `preflight`.
report="$root/../preflight-${head:0:12}.md"
exec > >(tee "$report")
echo "preflight: the report is also in $(cd "$root/.." && pwd)/preflight-${head:0:12}.md" >&2

echo "\`tools/preflight.sh\` at \`${head:0:12}\`, against $base_says."
echo
echo "### Removed or renamed, still named"
echo
found=0
while read -r name kind; do
  hits=$( { git grep -nw -e "$name" "$head" -- '*.md' ':(exclude)CHANGELOG.md' || true
            git grep -nwE -e "//.*\\b$name\\b" "$head" -- '*.rs' || true; } | at_head)
  [ -z "$hits" ] && continue
  found=1
  echo "- \`$name\` ($kind):"
  printf '%s\n' "$hits" | sed -n '1,20s/^/  - /p'
  [ "$(echo "$hits" | wc -l)" -gt 20 ] && echo "  - and $(( $(echo "$hits" | wc -l) - 20 )) more"
done < "$tmp/gone"
while IFS=$'\t' read -r status old _new; do
  hits=$(git grep -nF -e "$old" "$head" -- ':(exclude)CHANGELOG.md' | at_head || true)
  [ -z "$hits" ] && continue
  found=1
  echo "- \`$old\` (file, ${status:0:1}):"
  printf '%s\n' "$hits" | sed -n '1,20s/^/  - /p'
  [ "$(echo "$hits" | wc -l)" -gt 20 ] && echo "  - and $(( $(echo "$hits" | wc -l) - 20 )) more"
done < <(git diff --name-status -M --diff-filter=DR "$base" "$head")
[ "$found" = 0 ] && echo "None found. A changed rule is not found by its name: search for its old wording."
echo

echo "### Expectations"
echo
found=0
expectation='(\.snap|^crates/flui-protocol/tests/schema/.*|\.stderr|(^|/)perf/baseline/.*|^perf/size\.toml|^deny\.toml|^typos\.toml|^\.github/zizmor\.yml)$'
while IFS=$'\t' read -r status path; do
  found=1
  echo "- $status \`$path\`: why the old expectation was wrong:"
done < <(git diff --name-status --no-renames "$base" "$head" | awk -F'\t' -v re="$expectation" '$1 != "A" && $2 ~ re')
git diff -U0 --no-color "$base" "$head" -- '*.rs' | awk '
  /^\+\+\+ / { file = substr($0, 7); next }
  /^@@/ { match($0, /\+[0-9]+/); line = substr($0, RSTART + 1, RLENGTH - 1) + 0; next }
  /^\+/ { if ($0 ~ /#\[ignore/) print file ":" line; line++ }
' > "$tmp/ignored"
while read -r at; do
  found=1
  echo "- a new \`#[ignore]\` at \`$at\`: why the test may stop running:"
done < "$tmp/ignored"
tests_in() { git show "$1:$2" 2>/dev/null | grep -cE '^[[:space:]]*#\[([a-z_]+::)?(test|rstest|test_case|wasm_bindgen_test)\b' || true; }
before=0; after=0; fewer=0
while IFS= read -r path; do
  b=$(tests_in "$base" "$path"); a=$(tests_in "$head" "$path")
  before=$((before + b)); after=$((after + a))
  if [ "$a" -lt "$b" ]; then
    found=1; fewer=$((fewer + 1))
    echo "- \`$path\` has $a tests, $b before: where each removed one went, or why it is gone:"
  fi
done < <(git diff --name-only --no-renames "$base" "$head" -- '*.rs')
# Tests moved between files leave the sum alone; the sum says how many left the change's files.
[ "$fewer" -gt 1 ] && echo "- all changed files together: $after tests, $before before."
[ "$found" = 0 ] && echo "None."
echo

echo "### Mutants"
echo
mutation_paths=':(glob)**/src/**/*.rs'
if [ "$no_mutants" = 1 ]; then
  echo "Not run (\`--no-mutants\`)."
elif git diff --quiet "$merge_base" "$head" -- "$mutation_paths"; then
  echo "None to run: the change touches no Rust source under a \`src/\`."
else
  tree="$root/../mutants-${head:0:12}"
  if [ -e "$tree" ]; then git worktree remove --force "$tree"; fi
  git worktree add -q --detach "$tree" "$head"
  git -C "$tree" diff "$merge_base" "$head" -- "$mutation_paths" > "$tree/change.diff"
  log="$tree.log"
  status=0
  (cd "$tree" && cargo heli --output full exec -- \
      cargo gamma run --workspace --in-diff change.diff "${test_packages[@]:-${default_test_packages[@]}}") > "$log" 2>&1 || status=$?
  tree=$(cd "$tree" && pwd)
  echo "The whole change's \`src/\` lines, in \`$tree\` (review-before-merge's \`mutants\`); the log is \`$tree.log\`."
  echo
  if [ "$status" != 0 ]; then
    echo "The run failed with exit $status; its last lines:"
    echo
    echo '```'
    tail -n 15 "$log"
    echo '```'
  else
    echo '```'
    grep -E '^[[:space:]]+(SURVIVED|UNCOVERED|TIMEOUT|OUTOFMEM) |^Summary' "$log" || echo "No summary in the log."
    echo '```'
    echo
    echo "Each SURVIVED or UNCOVERED line is a missing test or an equivalent mutant; the author says which."
  fi
fi

# Let tee write the last line before the script returns.
exec >&-
wait
