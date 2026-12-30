#!/usr/bin/env bash
# What a check of the perf baselines missed, as the Markdown list perf.yml puts into its issue
# (ADR-0572), the largest move first: a counter that rose by half is not looked for among a hundred
# that rose by one.
#
#   tools/perf-missed.sh <records>
#
# <records> is the directory FLUI_PERF_OUT named in that run: each `<scenario>.check` of it holds the
# differences the check failed on, one a line (flui_testing::perf). Of more than 80 the rest is
# counted, since an issue comment holds 65 536 characters. It prints nothing where nothing missed.
set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: tools/perf-missed.sh <records>" >&2
  exit 2
fi

shopt -s nullglob
checks=("$1"/*.check)
if [ "${#checks[@]}" -eq 0 ]; then exit 0; fi

# A key in front of each line, what it moved in percent, is sorted by and cut off again. A line that
# names no two values (a counter its file lacks) stands first, since nothing says how much that is.
awk '
  {
    scenario = FILENAME
    sub(/.*\//, "", scenario)
    sub(/\.check$/, "", scenario)
    percent = ""
    key = "inf"
    if (match($0, /[0-9]+ -> [0-9]+/)) {
      split(substr($0, RSTART, RLENGTH), values, " -> ")
      if (values[1] > 0) {
        moved = (values[2] - values[1]) * 100 / values[1]
        percent = sprintf(" (%+.1f%%)", moved)
        key = sprintf("%.4f", moved < 0 ? -moved : moved)
      }
    }
    printf "%s\t- `%s` %s%s\n", key, scenario, $0, percent
  }' "${checks[@]}" |
  LC_ALL=C sort -t "$(printf '\t')" -k1,1gr -k2,2 |
  cut -f2- |
  awk 'NR <= 80 { print } END { if (NR > 80) print "- and " NR - 80 " more, in the log of the run" }'
