#!/usr/bin/env bash
# The cases of tools/perf-missed.sh, run by CI's `checks` job: a night that misses is the only other
# time it runs.
set -uo pipefail

missed="$(cd "$(dirname "$0")" && pwd)/perf-missed.sh"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
failed=0

expect() {
  local case=$1 want=$2 got
  got=$("$missed" "$tmp" 2>&1) || got="fails: $got"
  if [ "$got" != "$want" ]; then
    printf '::error file=tools/perf-missed.test.sh::%s: expected [%s], got [%s]\n' "$case" "$want" "$got"
    failed=1
  fi
}

expect "no check left a record" ''

: > "$tmp/clean.check"
expect "every check passed" ''

printf 'allocations: rose 1000 -> 1002\nlayouts: rose 0 -> 4\n' > "$tmp/wide.check"
printf 'instructions: rose 200 -> 286\n' > "$tmp/steep.check"
printf 'nodes: fell 40 -> 30 (work went missing, or bless it)\n' > "$tmp/fewer.check"
printf 'instructions: not in the file\n' > "$tmp/new.check"
# shellcheck disable=SC2016 # the backticks are Markdown
expect "the largest move first" '- `new` instructions: not in the file
- `wide` layouts: rose 0 -> 4
- `steep` instructions: rose 200 -> 286 (+43.0%)
- `fewer` nodes: fell 40 -> 30 (work went missing, or bless it) (-25.0%)
- `wide` allocations: rose 1000 -> 1002 (+0.2%)'

rm "$tmp"/*.check
for number in $(seq 1 83); do echo "bytes: rose 100 -> $((100 + number))"; done > "$tmp/many.check"
got=$("$missed" "$tmp")
if [ "$(wc -l <<< "$got")" -ne 81 ] || [ "$(tail -1 <<< "$got")" != "- and 3 more, in the log of the run" ]; then
  printf '::error file=tools/perf-missed.test.sh::a long list: got [%s]\n' "$got"
  failed=1
fi

exit "$failed"
