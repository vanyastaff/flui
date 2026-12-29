#!/usr/bin/env bash
# Names the commit that moved each perf scenario (ADR-0572). perf.yml's scheduled run calls it when
# its check of main fails; tools/perf-culprit.test.sh calls it over a repository of its own.
#
#   tools/perf-culprit.sh <good> <bad> <scenario>...
#
# <good> is a commit whose check passed, <bad> one whose check missed the scenarios named. The counts
# are exact, so each scenario has a first commit of <good>..<bad> (first parents) at which it misses,
# and a search by halves finds it in about log2 of the range's length runs. Several scenarios share
# the runs: one run says which of them miss at its commit.
#
#   PERF_CULPRIT_RUN       the check, a shell command run in the checkout at each commit tried with
#                          FLUI_PERF_OUT naming an empty directory. The holder writes a
#                          `<scenario>.check` there for each scenario it checked, the differences
#                          it fails on and empty when it passes (flui_testing::perf). Its exit
#                          status is not read: a commit that leaves no `.check` did not build or run,
#                          or is older than that record, and the search goes around it.
#   PERF_CULPRIT_MAX_RUNS  the runs the search may spend, 16 unless set; what is left unfound
#                          then is reported with the range it was narrowed to.
#
# It prints a Markdown list, one line a finding, and leaves the checkout where it found it:
#
#   - <commit> <subject>: `scenario`, `scenario`     the first commit at which they miss
#   - one of <n> commits, <first>..<last>: ...       narrowed no further, and why
#   - at <good> already: ...                         the miss is older than the range
#   - with no commit since <good>: ...               <good> is <bad>: the runner moved, not the code
set -euo pipefail

if [ $# -lt 3 ]; then
  echo "usage: tools/perf-culprit.sh <good> <bad> <scenario>..." >&2
  exit 2
fi
: "${PERF_CULPRIT_RUN:?the check to run at each commit}"
max_runs=${PERF_CULPRIT_MAX_RUNS:-16}

good=$(git rev-parse --verify "$1^{commit}")
bad=$(git rev-parse --verify "$2^{commit}")
shift 2
remaining=("$@")

work=$(mktemp -d)
[ -n "$work" ] && [ -d "$work" ] || exit 1
start=$(git symbolic-ref -q --short HEAD || git rev-parse HEAD)
trap 'git checkout -q "$start" 2> /dev/null || true; rm -rf "$work"' EXIT

mapfile -t commits < <(git rev-list --first-parent --reverse "$good..$bad")
runs=0

short() { git rev-parse --short=12 "$1"; }

# listed <scenario>...: the names as the report prints them.
listed() {
  local name out=
  for name in "$@"; do out+="${out:+, }\`$name\`"; done
  printf '%s' "$out"
}

# try <commit>: runs the check there unless it ran before. "$work/<commit>" then holds the scenarios
# that miss there, and "$work/<commit>.unjudged" exists in its place when the check left no record.
try() {
  local commit=$1 out="$work/out" file
  if [ -e "$work/$commit" ] || [ -e "$work/$commit.unjudged" ]; then return 0; fi
  runs=$((runs + 1))
  echo "perf-culprit: run $runs at $(git log -1 --format='%h %s' "$commit")" >&2
  git checkout -q --detach "$commit"
  rm -rf "$out"
  mkdir "$out"
  FLUI_PERF_OUT="$out" bash -c "$PERF_CULPRIT_RUN" >&2 || true
  if compgen -G "$out/*.check" > /dev/null; then
    for file in "$out"/*.check; do
      if [ -s "$file" ]; then basename "$file" .check; fi
    done > "$work/$commit"
  else
    : > "$work/$commit.unjudged"
  fi
}

# hits <commit>: the scenarios still sought that miss at a commit already tried, one a line.
hits() {
  local name
  for name in "${remaining[@]}"; do
    if grep -qxF -- "$name" "$work/$1"; then echo "$name"; fi
  done
}

# found <scenario>...: they are reported, and sought no longer.
found() {
  local name kept=()
  for name in "${remaining[@]}"; do
    case " $* " in
      *" $name "*) ;;
      *) kept+=("$name") ;;
    esac
  done
  remaining=("${kept[@]}")
}

# The caller's run of <bad> is the first answer; the search does not repeat it.
printf '%s\n' "${remaining[@]}" > "$work/$bad"

if [ "${#commits[@]}" -eq 0 ]; then
  echo "- with no commit since $(short "$good"): $(listed "${remaining[@]}")"
  exit 0
fi

try "$good"
if [ -e "$work/$good.unjudged" ]; then
  echo "- not searched, the check left no record at $(short "$good"): $(listed "${remaining[@]}")"
  exit 0
fi
mapfile -t older < <(hits "$good")
if [ "${#older[@]}" -gt 0 ]; then
  echo "- at $(short "$good") already: $(listed "${older[@]}")"
  found "${older[@]}"
fi

# `low` is the index of the last commit known to miss none of what is still sought, -1 for <good>;
# `high` the index of the first known to miss some of it.
low=-1
last=$((${#commits[@]} - 1))
while [ "${#remaining[@]}" -gt 0 ]; do
  high=$last
  spent=
  while :; do
    candidates=()
    for ((index = low + 1; index < high; index++)); do
      if [ ! -e "$work/${commits[index]}.unjudged" ]; then candidates+=("$index"); fi
    done
    if [ "${#candidates[@]}" -eq 0 ]; then break; fi
    middle=${candidates[${#candidates[@]} / 2]}
    if [ ! -e "$work/${commits[middle]}" ] && [ "$runs" -ge "$max_runs" ]; then
      spent=1
      break
    fi
    try "${commits[middle]}"
    if [ -e "$work/${commits[middle]}.unjudged" ]; then continue; fi
    if [ -n "$(hits "${commits[middle]}")" ]; then high=$middle; else low=$middle; fi
  done

  if [ -n "$spent" ]; then
    echo "- one of $((high - low)) commits, $(short "${commits[low + 1]}")..$(short "${commits[high]}")," \
      "where the search spent its $max_runs runs: $(listed "${remaining[@]}")"
    break
  fi
  mapfile -t here < <(hits "${commits[high]}")
  if [ "$((high - low))" -eq 1 ]; then
    echo "- $(git log -1 --format='%h %s' "${commits[high]}"): $(listed "${here[@]}")"
  else
    echo "- one of $((high - low)) commits, $(short "${commits[low + 1]}")..$(short "${commits[high]}")," \
      "the earlier of which left no record: $(listed "${here[@]}")"
  fi
  found "${here[@]}"
  low=$high
done
