#!/usr/bin/env bash
# What the runs of ci.yml over main say (ADR-0493). Two jobs of ci.yml call it, with the runner's
# GITHUB_* and a GH_TOKEN that reads the runs; tools/main-runs.test.sh calls it with a `gh` of its own.
#
#   tools/main-runs.sh passed                the address of the full lane that passed over this commit,
#                                            or nothing; fails when the runs could not be read
#   tools/main-runs.sh verdict <result>      what this run, whose `ci` ended so, changes: outputs for
#                                            .github/actions/tracking-issue
set -euo pipefail

runs=repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs

passed() {
  # A scheduled run that took the lane `none` is green too, and no pass: a job only the full lane has
  # tells them apart. Oldest first, because the runs after a pass are the ones that took `none`.
  gh api "$runs?head_sha=$GITHUB_SHA&status=success&per_page=100" --jq "[.workflow_runs[]
      | select(.head_sha == \"$GITHUB_SHA\" and (.event == \"schedule\" or .event == \"workflow_dispatch\"))
      ] | reverse[] | \"\\(.id) \\(.html_url)\"" |
    while read -r id url; do
      full=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$id/jobs?per_page=100" \
        --jq 'any(.jobs[]; .name == "miri" and .conclusion == "success")') || exit 1
      if [ "$full" = true ]; then
        echo "$url"
        break
      fi
    done
}

verdict() {
  local result=$1 head green merge='CI is red on main' full='The full lane is red on main'
  local own=$full closing='full lane' counted='.event != "push" and '
  if [ "$GITHUB_EVENT_NAME" = push ]; then own=$merge closing='merge or full lane' counted=; fi

  # Runs of a kind end in the order of their commits, except one that is run again: main may have
  # moved on, and its answer is not main's.
  head=$(gh api "repos/$GITHUB_REPOSITORY/commits/main" --jq .sha) || head=
  if [ "$head" != "$GITHUB_SHA" ] && [ "$GITHUB_RUN_ATTEMPT" -gt 1 ]; then result=stale; fi

  echo "title=$own"
  echo "outcome=$result"
  echo "closing=$closing"
  # The full lane holds the gate, but of a merge after its commit it says nothing.
  if [ "$own" = "$full" ] && [ "$head" = "$GITHUB_SHA" ] && [ "$result" = success ]; then
    echo "also_closes=$merge"
  fi
  if [ "$result" = failure ]; then
    # Run ids grow with time, and so does main: an earlier run is of an earlier commit or of this one.
    green=$(gh api "$runs?branch=main&status=success&per_page=100" --jq "[.workflow_runs[]
        | select($counted.event != \"pull_request\" and .id < $GITHUB_RUN_ID and .head_sha != \"$GITHUB_SHA\")
        ][0].head_sha // empty") || green=
    if [ -n "$green" ]; then
      echo "merged=Merged since the last green one: $GITHUB_SERVER_URL/$GITHUB_REPOSITORY/compare/$green...$GITHUB_SHA"
    fi
  fi
}

"$@"
