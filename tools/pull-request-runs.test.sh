#!/usr/bin/env bash
# The cases of tools/pull-request-runs.sh, run by CI's `checks` job before the list itself: what
# counts as running on a pull request, which forms are refused, and that a list which differs fails in
# both directions.
set -uo pipefail

list_runs="$(cd "$(dirname "$0")" && pwd)/pull-request-runs.sh"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
failed=0

wrong() {
  printf '::error file=tools/pull-request-runs.test.sh::%s: expected [%s], got [%s]\n' "$1" "$2" "$3"
  failed=1
}

# expect <case> <the list it prints> <workflow text> [<file name>]
expect() {
  local got
  rm -rf "$tmp/w" && mkdir "$tmp/w" && printf '%s\n' "$3" > "$tmp/w/${4:-a.yml}"
  got=$("$list_runs" "$tmp/w" 2>&1) || got="exit $?: $got"
  [ "$got" = "$2" ] || wrong "$1" "$2" "$got"
}

# refuse <case> <workflow text>: the run fails and names what it could not read
refuse() {
  local got
  rm -rf "$tmp/w" && mkdir "$tmp/w" && printf '%s\n' "$2" > "$tmp/w/a.yml"
  if got=$("$list_runs" "$tmp/w" 2>&1) || [[ "$got" != *"cannot read"* ]]; then
    wrong "$1" "a refusal" "$got"
  fi
}

one=$'jobs:\n  one:\n    runs-on: x\n    steps:\n      - run: go'

# Triggers.
expect "a trigger with its filter" $'a.yml on pull_request (paths: a/** b)\na.yml one: 1' \
  $'on:\n  pull_request:\n    paths:\n      - \'a/**\'\n      - "b"  # why\n'"$one"
expect "a trigger with its filter beside it" $'a.yml on pull_request ({types: [labeled]})\na.yml one: 1' \
  $'on:\n  pull_request: {types: [labeled]}\n'"$one"
expect "one trigger on the line" $'a.yml on pull_request\na.yml one: 1' "on: pull_request
$one"
expect "a list on the line" $'a.yml on [push, pull_request]\na.yml one: 1' "on: [push, pull_request]
$one"
expect "a map over lines" $'a.yml on { pull_request: {} }\na.yml one: 1' $'on: {\n  pull_request: {}\n  }\n'"$one"
expect "a list below" $'a.yml on pull_request\na.yml one: 1' $'on:\n  - "schedule"\n  - "pull_request"\n'"$one"
expect "a list at the margin" $'a.yml on pull_request\na.yml one: 1' $'on:\n- pull_request\n'"$one"
expect "a dash alone in the list of triggers" $'a.yml on  (pull_request)\na.yml one: 1' \
  $'on:\n  - schedule\n  - # why\n    pull_request\n'"$one"
expect "a quoted key, and jobs before it" $'a.yml on pull_request_target\na.yml one: 1' \
  "$one"$'\n"on":\n  pull_request_target:'
expect "a push to any branch" $'a.yml on push (paths: [a])\na.yml one: 1' $'on:\n  push:\n    paths: [a]\n'"$one"
expect "a push to a branch beside main" $'a.yml on push (branches: [main, dev])\na.yml one: 1' \
  $'on:\n  push:\n    branches: [main, dev]\n'"$one"
expect "a run started by another run" $'a.yml on workflow_run (workflows: [CI])\na.yml one: 1' \
  $'on:\n  workflow_run:\n    workflows: [CI]\n'"$one"
expect "the other extension" $'a.yaml on pull_request\na.yaml one: 1' "on: pull_request
$one" a.yaml
expect "nothing a pull request starts" "" $'on: # not pull_request\n  push:\n    branches: [main]\n    paths: [a]
  schedule:\n    - cron: "0 0 * * *"\n  workflow_dispatch:\n  merge_group:\n  release:\n  repository_dispatch:
# pull_request\nconcurrency:\n  cancel-in-progress: ${{ github.event_name == \'pull_request\' }}\n'"$one"
expect "a list of others on the line" "" "on: [schedule, workflow_dispatch]
$one"
expect "a push of a tag" "" $'on:\n  push:\n    tags: ["v*"]\n'"$one"
expect "a push to main as a list" "" $'on:\n  push:\n    branches:\n      - main\n'"$one"

# Jobs, steps and matrices.
expect "four spaces a level" $'a.yml on pull_request\na.yml one: 2' \
  $'on:\n    pull_request:\njobs:\n    one:\n        steps:\n            - run: go\n            - run: go'
expect "steps beside their key" $'a.yml on pull_request\na.yml one: 2' \
  $'on: pull_request\njobs:\n  one:\n    "steps":\n    - run: go\n    - run: go'
expect "a list inside a step" $'a.yml on pull_request\na.yml one: 1' \
  $'on: pull_request\njobs:\n  one:\n    steps:\n      - name: go\n        run: |\n          - no step'
expect "a dash alone, and one before a comment" $'a.yml on pull_request\na.yml one: 3\na.yml two: 1' \
  $'on: pull_request\njobs:\n  one:\n    steps:\n      - run: go\n      - # why\n        run: go\n      -\n        run: go
  two:\n    steps:\n    - # why\n      if: needs.plan.outputs.lane == \'full\'\n      run: go\n    - run: go'
expect "a job in another workflow" $'a.yml on pull_request\na.yml one: uses ./.github/workflows/b.yml' \
  $'on: pull_request\njobs:\n  one:\n    uses: ./.github/workflows/b.yml'
expect "the workflow it calls" $'a.yml on workflow_call\na.yml one: 1' $'on:\n  workflow_call:\n'"$one"
expect "matrices, each its own job's" $'a.yml on pull_request
a.yml one: 1, matrix: include: - a: 1 b: 2 - a: 3
a.yml two: 1, {matrix: {a: [1, 2]}}
a.yml three: 1' $'on: pull_request\njobs:
  one:\n    strategy:\n      fail-fast: false\n      matrix:\n        include:\n          - a: 1\n            b: 2
          - a: 3\n      max-parallel: 2\n    steps:\n      - run: go
  two:\n    strategy: {matrix: {a: [1, 2]}}\n    steps:\n      - run: go
  three:\n    steps:\n      - run: go'
refuse "a job on one line" $'on: pull_request\njobs:\n  one: {steps: [{run: go}]}'
refuse "steps on one line" $'on: pull_request\njobs:\n  one:\n    steps: [{run: go}]'
refuse "steps from elsewhere" $'on: pull_request\njobs:\n  one:\n    steps: *shared'
refuse "no jobs" $'on: pull_request\njobs:'
refuse "jobs on one line" $'on: pull_request\njobs: {one: {steps: [{run: go}]}}'
refuse "no trigger" "$one"

# Conditions. A condition holds for a step and for a job alike.
full="needs.plan.outputs.lane == 'full'"
condition() { # <case> <counted: 1 or 0> <condition> [<triggers, on the line of `on`>]
  local on=${4:-pull_request} jobs
  jobs="  two:"$'\n    steps:\n      - run: go\n      - name: x\n'"        if: $3"$'\n        run: |\n'"          if: $full"
  jobs+=$'\n  three:\n'"    if: $3"$'\n    steps:\n      - run: go\n  # last\n# last\n  four:\n    steps:\n      - run: go'
  expect "$1" "a.yml on $on
a.yml two: $((1 + $2))$([ "$2" = 1 ] && printf '\na.yml three: 1')
a.yml four: 1" "on:${4:+ $4}$([ $# = 4 ] || printf "\n  pull_request:")
jobs:
$jobs"
}
condition "the full lane" 0 "$full"
condition "the full lane and more, over two lines" 0 $'>-\n          ${{ !cancelled()\n          && '"$full }}"
condition "a push" 0 "github.event_name == 'push'"
condition "main, over two lines" 0 $'>-\n          ${{ !cancelled()\n          && github.ref == \'refs/heads/main\' }}'
condition "any event but a pull request" 0 "github.event_name != 'pull_request' # why"
condition "always" 1 "always()"
condition "a pull request" 1 "github.event_name == 'pull_request'"
condition "the wide lane or the full one" 1 "needs.plan.outputs.lane == 'wide' || $full"
condition "not the full lane" 1 "needs.plan.outputs.lane != 'full'"
condition "a negation around it" 1 "\${{ !($full) }}"
condition "a negation around several" 1 "\${{ !(matrix.a && $full && matrix.b) }}"
condition "an alternative behind it" 1 "$full && matrix.a || matrix.b"
condition "a function of it" 1 "case($full, false, true)"
condition "text beside the expression" 1 "\${{ $full }} && true"
condition "text before an expression of several" 1 "x \${{ matrix.a && $full && matrix.b }}"
condition "two expressions" 1 "\${{ $full }} && \${{ $full }}"
condition "a comparison with false" 1 "($full) == false"
condition "a comparison with what is not true" 1 "($full) != true"
condition "a push, the trigger on the line" 0 "github.event_name == 'push'" pull_request
condition "main, where a second trigger of a list runs on main" 1 "github.ref == 'refs/heads/main'" "[pull_request, workflow_run]"
condition "main, where the event runs on main" 1 "github.ref == 'refs/heads/main'" pull_request_target
condition "a push, where any push starts it" 1 "github.event_name == 'push'" "[push, pull_request]"
condition "the full lane, where any push starts it" 0 "$full" "[push, pull_request]"

expect "main, where a second trigger of a map runs on main" $'a.yml on pull_request pull_request_target\na.yml one: 1' \
  $'on:\n  pull_request:\n  pull_request_target:\njobs:\n  one:\n    steps:\n      - if: github.ref == \'refs/heads/main\'\n        run: go'

# --check against a list with the same number of steps, one less and one more, and over a workflow it
# cannot read.
printf 'on: pull_request\n%s\n' "$one" > "$tmp/w/a.yml"
for case in 0:1 1:0 1:2; do
  printf 'a.yml on pull_request\na.yml one: %s\n' "${case#*:}" > "$tmp/list"
  "$list_runs" --check "$tmp/w" "$tmp/list" > /dev/null
  got=$?
  [ "$got" = "${case%:*}" ] || wrong "--check against ${case#*:} steps" "exit ${case%:*}" "exit $got"
done
printf 'on: pull_request\njobs:\n  one:\n    steps: *shared\n' > "$tmp/w/a.yml"
printf 'a.yml on pull_request\na.yml one: 0\n' > "$tmp/list"
if "$list_runs" --check "$tmp/w" "$tmp/list" > /dev/null 2>&1; then wrong "--check over what it cannot read" "exit 1" "exit 0"; fi
exit "$failed"
