#!/usr/bin/env bash
# Names the commit that moved each perf scenario (ADR-0572). perf.yml's scheduled run calls it when
# its check of main fails; tools/perf-culprit.test.sh calls it over a repository of its own.
#
#   tools/perf-culprit.sh <good> <bad> <scenario>...
#
# <good> is a commit whose check passed, <bad> one whose check missed the scenarios named. A scenario whose
# baseline file was written after <good> is sought from the commit that wrote it last. The counts
# are exact, so each scenario has a first commit of <good>..<bad> (first parents) at which it misses,
# and a search by halves finds it in about log2 of the range's length runs. Several scenarios share
# the runs: one run says which of them miss at its commit.
#
#   PERF_CULPRIT_RUN       the check, a shell command run in the checkout at each commit tried with
#                          FLUI_PERF_OUT naming an empty directory. The holder writes a
#                          `<scenario>.check` there for each scenario it checked, the differences
#                          it fails on and empty when it passes (flui_testing::perf). Its exit
#                          status is not read. A scenario with no `.check` at a commit was not judged
#                          there (the commit did not build, the scenario did not reach its hold, or
#                          the commit is older than that record): the commit is never read as
#                          clear of it, and the search goes around it.
#   PERF_CULPRIT_MAX_RUNS  the runs the search may spend, 16 unless set; what is left unfound
#                          then is reported with the range it was narrowed to.
#
# It prints a Markdown list, one line a finding, and leaves the checkout where it found it:
#
#   - <commit> <subject>: `scenario`, `scenario`     the first commit at which they miss
#   - one of <n> commits, <first>..<last>: ...       narrowed no further, and why
#   - at <commit> already: ...                       it missed where its search began, <good> or the commit
#                                                  that wrote its file: the miss is older, or came with it
#   - with no commit since <commit>: ...             the search began at <bad>: <bad> wrote the file, or the
#                                                  runner moved and not the code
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

# try <commit>: runs the check there unless it ran before. "$work/<commit>.miss" then holds the
# scenarios whose check failed there and "$work/<commit>.pass" those whose check passed, one a line.
# A scenario in neither left no record at that commit: it was not judged there.
try() {
  local commit=$1 out="$work/out" file
  if [ -e "$work/$commit.miss" ]; then return 0; fi
  runs=$((runs + 1))
  echo "perf-culprit: run $runs at $(git log -1 --format='%h %s' "$commit")" >&2
  git checkout -q --detach "$commit"
  rm -rf "$out"
  mkdir "$out"
  FLUI_PERF_OUT="$out" bash -c "$PERF_CULPRIT_RUN" >&2 || true
  : > "$work/$commit.miss"
  : > "$work/$commit.pass"
  for file in "$out"/*.check; do
    if [ -s "$file" ]; then
      basename "$file" .check >> "$work/$commit.miss"
    elif [ -e "$file" ]; then
      basename "$file" .check >> "$work/$commit.pass"
    fi
  done
}

# sought <commit> <miss|pass>: the scenarios still sought that a commit already tried lists so.
sought() {
  local name
  for name in "${remaining[@]}"; do
    if grep -qxF -- "$name" "$work/$1.$2"; then echo "$name"; fi
  done
}

# verdict <commit>: what a commit already tried says of the scenarios still sought. `miss`: one of
# them misses there. `clear`: each of them passed there. `unknown`: none misses and one left no record,
# so the commit may hold that one's miss and bounds the search from neither side.
verdict() {
  if [ -n "$(sought "$1" miss)" ]; then
    echo miss
  elif [ "$(sought "$1" pass | wc -l)" -eq "${#remaining[@]}" ]; then
    echo clear
  else
    echo unknown
  fi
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
printf '%s\n' "${remaining[@]}" > "$work/$bad.miss"
: > "$work/$bad.pass"

# What a scenario is held to is its file, so it is sought from the last commit that wrote it, or from
# <good> where none did since. The scenarios that share that commit are sought together.
declare -A sought_from=()
starts=()
for name in "${remaining[@]}"; do
  wrote=$(git log -1 --first-parent --format=%H "$good..$bad" -- ":(glob)**/perf/baseline/$name.toml")
  from=${wrote:-$good}
  if [ -z "${sought_from[$from]:-}" ]; then starts+=("$from"); fi
  sought_from[$from]+="$name "
done

# search: names the commits after "$from" at which the scenarios of `remaining` start to miss.
search() {
  local commits older passed candidates here last low high middle index spent
  mapfile -t commits < <(git rev-list --first-parent --reverse "$from..$bad")
  if [ "${#commits[@]}" -eq 0 ]; then
    echo "- with no commit since $(short "$from"): $(listed "${remaining[@]}")"
    return
  fi

  # What the range can say of a scenario starts at a commit where its check passed.
  try "$from"
  mapfile -t older < <(sought "$from" miss)
  if [ "${#older[@]}" -gt 0 ]; then
    echo "- at $(short "$from") already: $(listed "${older[@]}")"
    found "${older[@]}"
  fi
  mapfile -t passed < <(sought "$from" pass)
  if [ "${#passed[@]}" -lt "${#remaining[@]}" ]; then
    found "${passed[@]}"
    echo "- not searched, the check left no record at $(short "$from"): $(listed "${remaining[@]}")"
    remaining=("${passed[@]}")
  fi

  # Each turn names the first commit at which some of what is still sought misses, and takes those
  # scenarios out. `low` is the index of the last commit known to be clear of what is sought, -1 for
  # "$from", and `high` the index of the first known to miss some of it. A turn starts from the whole
  # range again, since a commit may be clear of one scenario and say nothing of another; the answers of
  # earlier turns are kept, so it runs the check only at commits not tried yet.
  last=$((${#commits[@]} - 1))
  while [ "${#remaining[@]}" -gt 0 ]; do
    low=-1
    high=$last
    spent=
    while :; do
      candidates=()
      for ((index = low + 1; index < high; index++)); do
        if [ ! -e "$work/${commits[index]}.miss" ] || [ "$(verdict "${commits[index]}")" != unknown ]; then
          candidates+=("$index")
        fi
      done
      if [ "${#candidates[@]}" -eq 0 ]; then break; fi
      middle=${candidates[${#candidates[@]} / 2]}
      if [ ! -e "$work/${commits[middle]}.miss" ] && [ "$runs" -ge "$max_runs" ]; then
        spent=1
        break
      fi
      try "${commits[middle]}"
      case $(verdict "${commits[middle]}") in
        miss) high=$middle ;;
        clear) low=$middle ;;
        unknown) ;;
      esac
    done

    # Only what misses at `high` is known to start in this range. The rest is sought on.
    mapfile -t here < <(sought "${commits[high]}" miss)
    if [ "$((high - low))" -eq 1 ]; then
      echo "- $(git log -1 --format='%h %s' "${commits[high]}"): $(listed "${here[@]}")"
    elif [ -n "$spent" ]; then
      echo "- one of $((high - low)) commits, $(short "${commits[low + 1]}")..$(short "${commits[high]}")," \
        "where the search spent its $max_runs runs: $(listed "${here[@]}")"
    else
      echo "- one of $((high - low)) commits, $(short "${commits[low + 1]}")..$(short "${commits[high]}")," \
        "the earlier of which left no record: $(listed "${here[@]}")"
    fi
    found "${here[@]}"
  done
}

for from in "${starts[@]}"; do
  read -ra remaining <<< "${sought_from[$from]}"
  search
done
