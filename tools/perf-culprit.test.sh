#!/usr/bin/env bash
# The cases of tools/perf-culprit.sh, run by CI's `checks` job: the search runs after a scheduled check
# of main has failed, so nothing else tries it before it is needed.
set -uo pipefail

culprit="$(cd "$(dirname "$0")" && pwd)/perf-culprit.sh"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
failed=0

# The check of a commit reads the commit's own file `state`: `broken` leaves no record, a name is a
# scenario that misses there, `~name` one that leaves no record there, and each other scenario of `a`,
# `b` and `c` passes. `+name` writes the baseline file of a scenario there. Each run adds a line to
# "$tmp/runs".
cat > "$tmp/check" <<'CHECK'
#!/usr/bin/env bash
echo run >> "$RUNS"
if grep -qx broken state; then exit 101; fi
for name in a b c; do
  if grep -qx -- "~$name" state; then continue; fi
  : > "$FLUI_PERF_OUT/$name.check"
  if grep -qx -- "$name" state; then echo "count: rose 1 -> 2" > "$FLUI_PERF_OUT/$name.check"; fi
done
[ ! -s state ]
CHECK
chmod +x "$tmp/check"
export RUNS="$tmp/runs" PERF_CULPRIT_RUN="$tmp/check"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null

# history <state>...: a repository whose commit N, from 0, has the Nth state (`a,b` is two scenarios, `-`
# none) and the subject `cN`. Commit 0 is the good one.
history() {
  local state name number=0
  rm -rf "$tmp/repo"
  git init -q -b main "$tmp/repo"
  for state in "$@"; do
    if [ "$state" = - ]; then state=; fi
    printf '%s' "$state" | tr , '\n' | sed '$a\' > "$tmp/repo/state"
    for name in $(sed -n "s/^+//p" "$tmp/repo/state"); do
      mkdir -p "$tmp/repo/crates/x/perf/baseline"
      echo "$number" > "$tmp/repo/crates/x/perf/baseline/$name.toml"
    done
    git -C "$tmp/repo" add .
    git -C "$tmp/repo" commit -q --allow-empty -m "c$number"
    number=$((number + 1))
  done
}

# expect <case> <output, commit hashes left out> [<the most runs it may take>] -- <scenario>...
# A search that does not end is stopped after a minute and fails its case.
expect() {
  local case=$1 want=$2 most= got good
  shift 2
  if [ "$1" != -- ]; then
    most=$1
    shift
  fi
  shift
  : > "$RUNS"
  good=$(git -C "$tmp/repo" rev-list --max-parents=0 HEAD)
  got=$(cd "$tmp/repo" && timeout 60 "$culprit" "$good" HEAD "$@" 2> /dev/null |
    sed -E 's/\b[0-9a-f]{7,12}\b/H/g') || got="fails"
  if [ "$got" != "$want" ]; then
    printf '::error file=tools/perf-culprit.test.sh::%s: expected [%s], got [%s]\n' "$case" "$want" "$got"
    failed=1
  fi
  if [ -n "$most" ] && [ "$(wc -l < "$RUNS")" -gt "$most" ]; then
    printf '::error file=tools/perf-culprit.test.sh::%s: %s runs, over %s\n' \
      "$case" "$(wc -l < "$RUNS")" "$most"
    failed=1
  fi
  if [ "$(git -C "$tmp/repo" symbolic-ref --short HEAD 2> /dev/null)" != main ]; then
    printf '::error file=tools/perf-culprit.test.sh::%s: the checkout was left off its branch\n' "$case"
    failed=1
    git -C "$tmp/repo" checkout -q main
  fi
}

history - - - a a a
expect "the first commit that misses" '- H c3: `a`' -- a

history - a
expect "a range of one commit takes one run, of the good one" '- H c1: `a`' 1 -- a

# 64 commits after the good one: the run of the good commit and six halvings.
states=(-)
for number in $(seq 1 64); do
  if [ "$number" -ge 41 ]; then states+=(a); else states+=(-); fi
done
history "${states[@]}"
expect "a long range is searched by halves" '- H c41: `a`' 7 -- a

history - a a a,b a,b
expect "two scenarios, two commits" '- H c1: `a`
- H c3: `b`' -- a b

history - - a,b a,b
expect "two scenarios of one commit share a line" '- H c2: `a`, `b`' -- a b

# `b` misses at the good commit, and at c1 it is not what is sought.
history b b a,b a,b
expect "a miss older than the range" '- at H already: `b`
- H c2: `a`' -- a b

# A scenario mended and broken again inside the range is named at a commit where it starts to miss.
history - a - a
expect "the last start of a miss" '- H c3: `a`' -- a

history - broken broken a
expect "commits that leave no record" '- one of 3 commits, H..H, the earlier of which left no record: `a`' -- a

history - broken - a
expect "the search goes around one" '- H c3: `a`' -- a

history broken - a
expect "a good commit that leaves no record" '- not searched, the check left no record at H: `a`' -- a

history "${states[@]}"
PERF_CULPRIT_MAX_RUNS=3 expect "a search out of runs" \
  '- one of 16 commits, H..H, where the search spent its 3 runs: `a`' 3 -- a

# `a` starts to miss at c1 and leaves no record at c2, where `b` passes: c2 is not clear of `a`.
history - a '~a' '~a' a,b
expect "a commit that judged another scenario is not clear of this one" '- H c1: `a`
- H c4: `b`' -- a b

history - '~a' '~a' a
expect "a scenario that left no record before it missed" \
  '- one of 3 commits, H..H, the earlier of which left no record: `a`' -- a

history '~a' - a,b
expect "a scenario with no record at the good commit" '- not searched, the check left no record at H: `a`
- H c2: `b`' -- a b

# `a` misses from c5 and `b` from c60. Four runs narrow `a` to c1..c8, where `b` passed.
states=(-)
for number in $(seq 1 64); do
  if [ "$number" -ge 60 ]; then
    states+=(a,b)
  elif [ "$number" -ge 5 ]; then
    states+=(a)
  else
    states+=(-)
  fi
done
history "${states[@]}"
PERF_CULPRIT_MAX_RUNS=4 expect "out of runs, each scenario keeps the range known of it" \
  '- one of 8 commits, H..H, where the search spent its 4 runs: `a`
- one of 32 commits, H..H, where the search spent its 4 runs: `b`' 4 -- a b

history -
expect "no commit after the good one" '- with no commit since H: `a`' 0 -- a

# A baseline file written inside the range is what its scenario is held to from there on.
history - a a +a - a
expect "a miss is sought from the commit that wrote the file last" '- H c5: `a`' 2 -- a

history - b b,+a b a,b
expect "scenarios whose files were written apart are sought apart" '- H c4: `a`
- H c1: `b`' -- a b

history - - a,+a a
expect "a file written with a value that did not hold" '- at H already: `a`' 1 -- a

history - a,+a
expect "a file the missing commit wrote itself" '- with no commit since H: `a`' 0 -- a

history broken - b,+a,b a,b
expect "a file written after a good commit that leaves no record" \
  '- H c3: `a`
- not searched, the check left no record at H: `b`' -- a b

got=$(cd "$tmp/repo" && "$culprit" HEAD HEAD 2>&1) && {
  printf '::error file=tools/perf-culprit.test.sh::no scenario named: expected a failure, got [%s]\n' "$got"
  failed=1
}

exit "$failed"
