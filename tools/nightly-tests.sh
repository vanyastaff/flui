#!/usr/bin/env bash
# Whether each test the platform table names ran in the night. crates/flui-native/platform-parity.toml
# marks a cell as checked by a runner where its `nightly` names a test, and a test that a filter leaves
# out, or that skips itself for want of a device, would leave the mark standing.
#
#   tools/nightly-tests.sh [<run id>]    the tests that did not pass on their host, one a line, and
#                                        exit 1; nothing, where each did
#
# The run is one of nightly-platforms.yml, this one by default. A test of X11 or Wayland may also have
# passed in the last full lane of ci.yml over main (ADR-0493), whose `test` jobs hold both hosts. It reads
# the logs of the jobs, so a step a lane gains is read without a word here. `gh` needs GH_TOKEN with
# `actions: read`.
#
# A test that prints `skipping <test>:` or `<test>: skipped` did not run. nextest shows what a passing
# test printed only under `--no-capture` or `--success-output`, so ci.yml's runs of flui-cli, which
# skip every live test without a word, are not read.
set -euo pipefail

api=repos/${GITHUB_REPOSITORY:?}/actions
run=${1:-${GITHUB_RUN_ID:?}}
table=$(cd "$(dirname "$0")/.." && pwd)/crates/flui-native/platform-parity.toml
table=${FLUI_PARITY_TABLE:-$table}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

# The tests of a log on stdin that passed and did not skip themselves, as `<binary>::<path>`. A step's
# skips are its own: what one compositor lacks the next one runs.
passed() {
  sed -E $'s/\x1b\\[[0-9;]*m//g; s/\r$//; s/^[^ ]*Z //' | awk '
    function flush(test, name) {
      for (test in ran) {
        name = test; sub(/.*::/, "", name)
        if (!(name in skipped)) print test
      }
      split("", ran); split("", skipped)
    }
    /^ +Starting [0-9]+ tests? across/ { flush() }
    /^ +(TRY [0-9]+ )?(PASS|LEAK) +\[.*\] +\(.*\) [^ ]+ [^ ]+$/ { ran[$(NF - 1) "::" $NF] = 1 }
    /^test [^ ]+ \.\.\. ok$/ { ran["flui-native::web_browser::" $2] = 1 }
    /skipping [a-z0-9_]+:/ { name = $0; sub(/.*skipping /, "", name); sub(/:.*/, "", name); skipped[name] = 1 }
    /[a-z0-9_]+: skipped/ { name = $0; sub(/: skipped.*/, "", name); sub(/.*[^a-z0-9_]/, "", name); skipped[name] = 1 }
    END { flush() }'
}

# read_jobs <run id> <jq test of a job>: appends what passed in each of those jobs to the file of each
# host it stands for
read_jobs() {
  local id name hosts host
  gh api "$api/runs/$1/jobs?per_page=100" --jq ".jobs[] | select($2) | \"\\(.id) \\(.name)\"" > "$dir/jobs"
  while read -r id name; do
    case $name in
      windows-latest\ * | Windows\ input\ *) hosts=windows ;;
      macos-latest\ *) hosts=macos ;;
      Wayland\ on\ *) hosts=wayland ;;
      Linux\ X11\ *) hosts=x11 ;;
      iOS\ *) hosts=ios ;;
      Android\ *) hosts=android ;;
      Web\ in\ *) hosts=web ;;
      test\ \(*) hosts='x11 wayland' ;;
      *) continue ;;
    esac
    gh api "$api/jobs/$id/logs" > "$dir/log"
    passed < "$dir/log" > "$dir/passed"
    if [ "$hosts" = 'x11 wayland' ]; then
      grep -v '^flui-cli' "$dir/passed" > "$dir/own" || true
      mv "$dir/own" "$dir/passed"
    fi
    for host in $hosts; do cat "$dir/passed" >> "$dir/$host.host"; done
  done < "$dir/jobs"
}

read_jobs "$run" '.status == "completed" and .conclusion != "skipped"'

# The last full lane: a run over a commit that has passed one skips its tests.
gh api "$api/workflows/ci.yml/runs?branch=main&event=schedule&status=completed&per_page=20" \
  --jq '.workflow_runs[].id' > "$dir/runs"
while read -r id; do
  read_jobs "$id" '(.name | startswith("test (")) and (.conclusion == "success" or .conclusion == "failure")'
  if [ -s "$dir/jobs" ]; then break; fi
done < "$dir/runs"

named=$(sed -n '/^nightly = {/p' "$table" | grep -oE '[a-z0-9]+ = "[^"]+"' | sort -u | tr -d '="')
if [ -z "$named" ]; then echo "::error::no test is named in $table"; exit 1; fi
missing=0
while read -r host test; do
  touch "$dir/$host.host"
  # The table names a test by the path of its source. A harness of its own prints the case alone,
  # `x11_window a_case` of `x11_input::a_case`: file and binary then agree in their first word.
  if ! awk -v test="$test" '
    BEGIN {
      name = test; sub(/.*::/, "", name)
      family = test; found = 1
      if (!sub(/_.*/, "_", family) || index(test, "::") == 0) family = ""
    }
    {
      end = length($0) - length(test)
      if (end > 1 && substr($0, end - 1) == "::" test) { found = 0; exit }
      if (family != "" && split($0, part, "::") == 3 && part[3] == name && index(part[2], family) == 1) { found = 0; exit }
    }
    END { exit found }' "$dir/$host.host"; then
    echo "$host: $test"
    missing=1
  fi
done <<< "$named"
exit "$missing"
