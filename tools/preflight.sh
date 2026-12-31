#!/usr/bin/env bash
# The preflight of a change: the three questions of AGENTS.md "Before each push" that a command
# answers better than its author. It prints, as Markdown for the pull request's `## Preflight`:
#
#   - each name the change removed or renamed that a document or a comment still names (item 13);
#   - each expectation the change edits: a snapshot, a `*.stderr`, a perf baseline, the size
#     budget, an exemption, a new `#[ignore]`, fewer tests in a file (item 14);
#   - each mutant of the change's own lines that survived or that no test reached (item 10), from a
#     cargo-gamma run in a worktree of its own, as docs/testing.md "A change's own lines" sets out;
#   - each break of the code that a comment of the change names and its test does not notice (item
#     10): only the breaks the change wrote are tried, and one that was never run is found here;
#   - a review record for the author to fill in once the review ends: who read the change, in how
#     many rounds, and the tokens the reads cost.
#
# It reads the commit, never the working tree (refusing a dirty checkout unless `--allow-dirty` is
# passed so the report always matches `HEAD`), and decides nothing: the author answers each line
# under `## Preflight` in the pull request (docs/testing.md, "A change's own lines").
#
#   tools/preflight.sh                       the change against its merge base with origin/main
#   tools/preflight.sh --since <commit>      a fix: names and expectations from <commit> on; the
#                                            mutation run still covers the whole change, which is
#                                            the diff review-before-merge checks its report against
#   tools/preflight.sh --test-package <crate>  a crate whose tests also judge the mutants, beside the
#                                            crates that own the changed lines (repeat it)
#   tools/preflight.sh --no-mutants          no mutation run (a change with no `src/` Rust has none)
#   tools/preflight.sh --no-breaks           the tests' breaks are not tried, and the report says how
#                                            many the change wrote
#   tools/preflight.sh --allow-dirty         allow uncommitted or untracked working-tree files
set -euo pipefail

since=''
no_mutants=0
no_breaks=0
allow_dirty=0
test_packages=()
while [ $# -gt 0 ]; do
  case "$1" in
    --since) since="${2:?--since needs a commit}"; shift 2 ;;
    --test-package) test_packages+=(--test-package "${2:?--test-package needs a crate}"); shift 2 ;;
    --no-mutants) no_mutants=1; shift ;;
    --no-breaks) no_breaks=1; shift ;;
    --allow-dirty) allow_dirty=1; shift ;;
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
if [ "$allow_dirty" = 0 ] && [ -n "$(git status --porcelain)" ]; then
  echo "preflight: the working tree has uncommitted or untracked changes; commit first so the report matches HEAD (or pass --allow-dirty)" >&2
  exit 2
fi

# Every diff the script parses, whatever the user's diff configuration: paths unquoted and with
# their a/ and b/ prefixes, no colour, no external diff.
gd() { git -c core.quotePath=false diff --no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/ "$@"; }
# `git grep` at a commit prints `<commit>:<path>:<line>:<text>`; keep `path:line` and a short text.
at_head() { sed -e "s/^$head://" -e "s/\`//g" -e 's/^\([^:]*:[0-9]*\):[[:space:]]*\(.\{0,120\}\).*/`\1` \2/'; }
# A list cut at 20 lines; sed reads its whole input, so a long list cannot stop the script on SIGPIPE.
listed() {
  printf '%s\n' "$1" | sed -n '1,20s/^/  - /p'
  local n
  n=$(printf '%s\n' "$1" | wc -l)
  if [ "$n" -gt 20 ]; then echo "  - and $((n - 20)) more"; fi
}

keyword='(fn|struct|enum|union|trait|type|const|static|mod|macro_rules!)'
item="^[[:space:]]*(#\\[[^]]*\\][[:space:]]*)*(pub(\\([^)]*\\))?[[:space:]]+)?((async|const|unsafe|extern \"[^\"]*\")[[:space:]]+)*$keyword[[:space:]]+(r#)?[A-Za-z_][A-Za-z0-9_]*"
items_on() { # the names of the items the diff's lines starting with $1 declare
  gd -U0 "$base" "$head" -- '*.rs' \
    | grep -vE '^(\+\+\+|---) ' | grep -E "^\\$1" | cut -c2- \
    | grep -oE "$item" | awk '{ sub(/^r#/, "", $NF); print $NF }' | grep -vx '_' | sort -u || true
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
  git grep -qwE "$keyword[[:space:]]+(r#)?$name" "$head" -- '*.rs' || echo "$name item" >> "$tmp/gone"
done
# A moved crate's manifest reads as a deletion and an addition, so its old name and features count.
# A crate renamed in place keeps its manifest's path: its old name counts when no manifest at the
# head declares it.
while IFS= read -r manifest; do
  for name in $(comm -23 <(features_at "$base" "$manifest") <(features_at "$head" "$manifest")); do
    echo "$name feature of \`$manifest\`" >> "$tmp/gone"
  done
  if git cat-file -e "$base:$manifest" 2>/dev/null; then
    package=$(git show "$base:$manifest" | sed -n '/^\[package\]/,/^\[/p' | sed -n 's/^name[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p')
    if [ -n "$package" ] && ! git grep -qE "^name[[:space:]]*=[[:space:]]*\"$package\"" "$head" -- '*Cargo.toml'; then
      echo "$package crate" >> "$tmp/gone"
    fi
  fi
done < <(gd --name-only --no-renames "$base" "$head" -- '*Cargo.toml')

report_body() {
  set -euo pipefail
  echo "\`tools/preflight.sh\` at \`${head:0:12}\`, against $base_says."
  echo
  echo "### Removed or renamed, still named"
  echo
  local found=0 name kind hits status old path at b a
  while read -r name kind; do
    hits=$( { git grep -nw -e "$name" "$head" -- '*.md' ':(exclude)CHANGELOG.md' || true
              git grep -nwE -e "//.*\\b$name\\b" "$head" -- '*.rs' || true; } | at_head)
    [ -z "$hits" ] && continue
    found=1
    echo "- \`$name\` ($kind):"
    listed "$hits"
  done < "$tmp/gone"
  while IFS=$'\t' read -r status old _; do
    hits=$( { git grep -nF -e "$old" "$head" -- ':(exclude)CHANGELOG.md' || true; } | at_head)
    [ -z "$hits" ] && continue
    found=1
    echo "- \`$old\` (file, ${status:0:1}):"
    listed "$hits"
  done < <(gd --name-status -M --diff-filter=DR "$base" "$head")
  if [ "$found" = 0 ]; then echo "None found. A changed rule is not found by its name: search for its old wording."; fi
  echo

  echo "### Expectations"
  echo
  found=0
  # An expectation added for new behaviour needs no reason, so additions are left out.
  local expectation=$'^[MDT][0-9]*\t(.*\\.snap|.*\\.stderr|crates/flui-protocol/tests/schema/.*|(.*/)?perf/baseline/.*|perf/size\\.toml|deny\\.toml|typos\\.toml|\\.github/zizmor\\.yml)$'
  while IFS=$'\t' read -r status path; do
    found=1
    echo "- $status \`$path\`: why the old expectation was wrong:"
  done < <(gd --name-status --no-renames "$base" "$head" | grep -E "$expectation" || true)
  gd -U0 "$base" "$head" -- '*.rs' | awk '
    /^\+\+\+ / { file = substr($0, 7); sub(/\t$/, "", file); next }
    /^@@/ { match($0, /\+[0-9]+/); line = substr($0, RSTART + 1, RLENGTH - 1) + 0; next }
    /^\+/ { if ($0 ~ /#\[ignore/) print file ":" line; line++ }
  ' > "$tmp/ignored"
  while IFS= read -r at; do
    found=1
    echo "- a new \`#[ignore]\` at \`$at\`: why the test may stop running:"
  done < "$tmp/ignored"
  # Each file is compared with what it was before, under its old name when git sees a rename.
  local before=0 after=0 fewer=0
  while IFS=$'\t' read -r status old path; do
    [ -n "$path" ] || path=$old
    b=$(tests_in "$base" "$old"); a=$(tests_in "$head" "$path")
    before=$((before + b)); after=$((after + a))
    if [ "$a" -lt "$b" ]; then
      found=1; fewer=$((fewer + 1))
      echo "- \`$path\` has $a tests, $b before: where each removed one went, or why it is gone:"
    fi
  done < <(gd --name-status -M "$base" "$head" -- '*.rs')
  # Tests moved between files leave the sum alone; the sum says how many left the change's files.
  if [ "$fewer" -gt 1 ]; then echo "- all changed files together: $after tests, $before before."; fi
  if [ "$found" = 0 ]; then echo "None."; fi
  echo

  echo "### Mutants"
  echo
  mutants
  echo

  echo "### Breaks the tests name"
  echo
  breaks
  echo

  # Read once the review ends, so a later look at the reports can tell fewer findings from fewer
  # reads (#3456).
  echo "### Review record"
  echo
  echo "Filled in by the author once the review ends."
  echo
  echo "- Readers: <the lenses and judge of review-before-merge, another reader, or the author alone>"
  echo "- Rounds: <reads of the change and of each fix>"
  echo "- Tokens: <the reads' output tokens as the workflow prints them, or \"not counted\">"
}
tests_in() { git show "$1:$2" 2>/dev/null | grep -cE '^[[:space:]]*#\[([a-z_]+::)?(test|rstest|test_case|wasm_bindgen_test)\b' || true; }

breaks() {
  local wrote log tried=() scheduler=()
  if git diff --quiet "$base" "$head" -- '*.rs'; then
    echo "None to try: the change touches no Rust source."
    return
  fi
  if cargo heli --version >/dev/null 2>&1; then scheduler=(heli); fi
  tried=(cargo ${scheduler[@]+"${scheduler[@]}"} run -q --locked -p red-checks -- --since "$base")
  log="$(cd "$root/.." && pwd)/breaks-${head:0:12}.log"
  if ! "${tried[@]}" --list > "$log" 2>&1; then
    echo "The breaks do not read; the end of \`$log\`:"
    echo
    echo '```'
    tail -n 15 "$log"
    echo '```'
    return 1
  fi
  wrote=$(grep -c ' breaks ' "$log" || true)
  if [ "$wrote" = 0 ]; then
    echo "None to try: the change writes no \`Red-check:\` diff."
    return
  fi
  if [ "$no_breaks" = 1 ]; then
    echo "$wrote written, not tried here (\`--no-breaks\`)."
    return
  fi
  "${tried[@]}" > "$log" 2>&1 || true
  # The last line counts them; without it the run stopped before its end.
  if ! grep -qE '^[0-9]+ noticed, [0-9]+ not$' "$log"; then
    echo "The run stopped before its end; the end of \`$log\`:"
    echo
    echo '```'
    tail -n 15 "$log"
    echo '```'
    return 1
  fi
  sed -nE '/^ *[0-9.]+ s  .*: noticed$/d; s/^ *[0-9.]+ s  /- /p' "$log"
  echo "$wrote written: $(tail -n 1 "$log"). A test that does not notice its break pins something else than it says, or a second guard gives the same answer."
}

mutants() {
  local mutation_paths=':(glob)**/src/**/*.rs' tree log status=0 report_json
  if [ "$no_mutants" = 1 ]; then
    echo "Not run (\`--no-mutants\`)."
    return
  fi
  if git diff --quiet "$merge_base" "$head" -- "$mutation_paths"; then
    echo "None to run: the change touches no Rust source under a \`src/\`."
    return
  fi
  tree="$(cd "$root/.." && pwd)/mutants-${head:0:12}"
  git worktree prune
  if [ -e "$tree" ]; then
    # Only an earlier run's worktree of this repository at this head is replaced.
    if [ "$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" = "$(git rev-parse --path-format=absolute --git-common-dir)" ] \
      && [ "$(git -C "$tree" rev-parse HEAD 2>/dev/null)" = "$head" ]; then
      git worktree remove --force "$tree"
    else
      echo "Not run: \`$tree\` exists and is not this repository's earlier run at this head."
      return 1
    fi
  fi
  git worktree add -q --detach "$tree" "$head"
  # The same command, byte for byte, as the diff review-before-merge compares it with.
  git -C "$tree" diff "$merge_base" "$head" -- "$mutation_paths" > "$tree/change.diff"
  # cargo-gamma judges with the tests of the packages `--test-package` names and no others, so the
  # packages that own the changed lines are named beside the ones the author adds.
  local dir judges=()
  while IFS= read -r dir; do
    # A package the change deletes has no lines left to mutate and no tests to judge them.
    git cat-file -e "$head:${dir:+$dir/}Cargo.toml" 2>/dev/null || continue
    judges+=(--test-package "$(git show "$head:${dir:+$dir/}Cargo.toml" | sed -n '/^\[package\]/,/^\[/p' | sed -n 's/^name[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p')")
  done < <(git -c core.quotePath=false diff --name-only "$merge_base" "$head" -- "$mutation_paths" | sed -e 's|^src/.*||' -e 's|/src/.*||' | sort -u)
  log="$tree.log"
  # heli schedules the run on a shared host; a host without it (a cloud session) runs cargo directly.
  local scheduler=()
  if cargo heli --version >/dev/null 2>&1; then scheduler=(cargo heli --output full exec --); fi
  # cargo-gamma asks rustc which `cfg`s are set, and rustc does not know those a build script sets:
  # it takes a module behind one for code the build leaves out and says nothing of its lines. They
  # are set for it here: those of a debug build (flui-app's build.rs), and on Linux those of its
  # hosts (flui-native's).
  local flags="${RUSTFLAGS:-} --cfg driver_agent --cfg native_journal"
  if [ "$(uname -s)" = Linux ]; then
    flags="$flags --cfg linux_host --cfg wayland_host --cfg x11_host --cfg native_loop"
  fi
  (cd "$tree" && RUSTFLAGS="$flags" ${scheduler[@]+"${scheduler[@]}"} \
      cargo gamma run --workspace --in-diff change.diff ${judges[@]+"${judges[@]}"} ${test_packages[@]+"${test_packages[@]}"}) > "$log" 2>&1 || status=$?
  echo "The whole change's \`src/\` lines, in \`$tree\` (review-before-merge's \`mutants\`); the log is \`$log\`."
  echo
  report_json="$tree/target/cargo-gamma/gamma-report.json"
  if [ "$status" != 0 ] || [ ! "$report_json" -nt "$tree/change.diff" ]; then
    echo "The run failed with exit $status; its last lines:"
    echo
    echo '```'
    tail -n 15 "$log"
    echo '```'
    return 1
  fi
  # Read from the report with the selections review-before-merge uses.
  jq -r '
    def kind: if .status == "Survived" and ((.statusReason // "") | test("^(timed out|out of memory): ")) then "TIMED OUT"
      elif .status == "Survived" then "SURVIVED" elif .status == "NoCoverage" then "UNCOVERED" else empty end;
    [.files | to_entries[] | .key as $f | .value.mutants[] | {k: kind, f: $f, l: .location.start.line, d: .description, m: .mutatorName}] as $all
    | ($all | map("- \(.k) `\(.f):\(.l)` \(.d | gsub("`"; "")) [\(.m)]") | .[]),
      "",
      "\([.files[].mutants[]] | length) mutants: \([.files[].mutants[] | select(.status == "Killed")] | length) killed, \($all | map(select(.k == "SURVIVED")) | length) survived, \($all | map(select(.k == "UNCOVERED")) | length) reached by no test, \($all | map(select(.k == "TIMED OUT")) | length) timed out or out of memory."
  ' "$report_json"
  echo
  echo "Each SURVIVED or UNCOVERED line is a missing test, an equivalent mutant or a line built only for another target; the author says which."
}

# The report goes to the terminal and to a file beside the checkout, which review-before-merge
# takes as its `preflight`. A run that stops early says so in the file, so it is never read as whole.
name="preflight-${head:0:12}${since:+-since-${base:0:12}}.md"
report="$(cd "$root/.." && pwd)/$name"
echo "preflight: the report is also in $report" >&2
set +e
report_body | tee "$report"
pipe_status=("${PIPESTATUS[@]}")
set -e
status=${pipe_status[0]}
if [ "$status" = 0 ] && [ "${pipe_status[1]:-0}" != 0 ]; then
  status=${pipe_status[1]}
fi
if [ "$status" != 0 ]; then
  printf '\n**The preflight stopped before its end (exit %s): this report is incomplete.**\n' "$status" | tee -a "$report"
  exit "$status"
fi
