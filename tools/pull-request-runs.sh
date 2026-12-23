#!/usr/bin/env bash
# What a pull request starts: a line per workflow with its trigger, and a line per job with its number
# of steps and its matrix. The `checks` job of ci.yml compares it with .github/pull-request-runs.txt,
# which grows only when the owner asks for it (docs/agents/tooling.md).
#
#   tools/pull-request-runs.sh [<workflow directory>]                        print the list
#   tools/pull-request-runs.sh > .github/pull-request-runs.txt               write it
#   tools/pull-request-runs.sh --check [<workflow directory> [<list>]]       fail where they differ
#
# A form this does not know counts as running, so an unusual one makes the list longer, never shorter:
# every trigger does but a schedule, a start by hand, the merge queue, a release and a push to main or
# of a tag; every job and step does but one whose `if:` plainly keeps it to the full lane or to an
# event of main. A workflow whose jobs or steps it cannot tell apart is an error. Two things it cannot
# see are a reader's to hold: a step that grows, and the steps inside a local action.
set -euo pipefail

check=0
if [ "${1:-}" = --check ]; then check=1; shift; fi
cd "$(dirname "$0")/.."
workflows=${1:-.github/workflows}
list=${2:-.github/pull-request-runs.txt}

runs() {
  local file failed=0
  for file in "$workflows"/*.yml "$workflows"/*.yaml; do
    [ -f "$file" ] || continue
    awk -v workflow="$(basename "$file")" '
      function unread(reason) {
        printf "::error file=%s::tools/pull-request-runs.sh cannot read %s\n", FILENAME, reason > "/dev/stderr"
        exit_status = 1
      }
      # The key a line opens, without its quotes, and what stands behind it on the line.
      function key_of(line) { sub(/:.*/, "", line); gsub(/["\047]/, "", line); return line }
      function value_of(line) {
        sub(/^[^:]*:[[:space:]]*/, "", line)
        return line
      }
      function joined(before, more) { return before == "" || more == "" ? before more : before " " more }

      # A trigger that no pull request and no push to its branch pulls.
      function quiet(name, filter) {
        if (name ~ /^(schedule|workflow_dispatch|repository_dispatch|merge_group|release)$/) return 1
        filter = " " filter " "; gsub(/[],[]/, " ", filter); gsub(/[[:space:]]+/, " ", filter)
        return name == "push" && (filter ~ / branches: main ([a-z-]+:|$)/ ||
          (filter ~ / tags: / && filter !~ / branches/))
      }
      # An `if:` that no pull request passes: terms joined by && alone, one of them false for each. In
      # any other form the same words may stand under a negation or beside an alternative.
      function elsewhere(condition,    terms, count, i, term, never) {
        sub(/^[>|][-+]?[[:space:]]+/, "", condition)
        if (index(condition, "${{")) {
          # Text around an expression makes a string of it, which is true.
          if (condition !~ /^[$][{][{][^}]*[}][}]$/) return 0
          condition = substr(condition, 4, length(condition) - 5)
        }
        if (index(condition, "||")) return 0
        count = split(condition, terms, /&&/)
        for (i = 1; i <= count; i++) {
          term = terms[i]
          gsub(/^[[:space:]]+|[[:space:]]+$/, "", term)
          if (gsub(/[(]/, "(", term) != gsub(/[)]/, ")", term)) return 0
          if (term == "needs.plan.outputs.lane == \047full\047") never = 1
          if (only_pull_request && (term == "github.event_name != \047pull_request\047" ||
              term == "github.ref == \047refs/heads/main\047" ||
              term ~ /^github[.]event_name == \047(push|schedule|workflow_dispatch|merge_group)\047$/)) never = 1
        }
        return never
      }

      /^[[:space:]]*(#|$)/ { next }
      {
        match($0, /^ */); depth = RLENGTH; text = substr($0, depth + 1)
        # A comment behind the text, unless a quote is open where it begins.
        if (match(text, /[[:space:]]#/)) {
          before = substr(text, 1, RSTART - 1)
          if (gsub(/"/, "\"", before) % 2 == 0 && gsub(/\047/, "\047", before) % 2 == 0) text = before
        }
        sub(/[[:space:]]+$/, "", text)
        item = (text ~ /^-( |$)/)
      }

      depth == 0 && !item {
        section = key_of(text)
        level = -1
        if (section == "on") inline = value_of(text)
        next
      }

      section == "on" && inline != "" { inline = joined(inline, text); next }
      section == "on" {
        if (level < 0) level = depth
        if (depth == level) {
          triggers++
          name[triggers] = item ? substr(text, 3) : key_of(text)
          filter[triggers] = item ? "" : value_of(text)
          gsub(/["\047]/, "", name[triggers])
        } else {
          sub(/^- +/, "", text); gsub(/["\047]/, "", text)
          filter[triggers] = joined(filter[triggers], text)
        }
      }

      section != "jobs" { next }
      level < 0 { level = depth }
      depth == level {
        jobs++
        job[jobs] = key_of(text); key = ""; key_depth = -1
        next
      }
      key_depth < 0 { key_depth = depth }
      depth == key_depth && !item {
        key = key_of(text); inner = -1; in_matrix = 0
        if (key == "if") job_if[jobs] = value_of(text)
        if (key == "uses") uses[jobs] = value_of(text)
        if (key == "strategy") matrix[jobs] = value_of(text)
        next
      }
      inner < 0 { inner = depth }
      key == "if" { job_if[jobs] = joined(job_if[jobs], text) }
      key == "strategy" {
        if (depth == inner && !item) in_matrix = (key_of(text) == "matrix")
        if (in_matrix) matrix[jobs] = joined(matrix[jobs], text)
      }
      key == "steps" && item && depth == inner {
        steps++
        of_job[steps] = jobs
        # Behind a dash alone the keys begin on the next line, two columns in.
        if (match(text, /^- +/)) { depth += RLENGTH; text = substr(text, RLENGTH + 1); field = depth }
        else field = depth + 2
      }
      key == "steps" && depth == field { in_if = (key_of(text) == "if"); if (in_if) text = value_of(text) }
      key == "steps" && in_if { step_if[steps] = joined(step_if[steps], text) }

      END {
        only_pull_request = 1
        if (inline != "") {
          rest = inline; gsub(/[]["\047{},:]/, " ", rest)
          count = split(rest, names, /[[:space:]]+/)
          for (i = 1; i <= count; i++) {
            if (names[i] == "" || quiet(names[i], "")) continue
            reached = " " inline
            if (names[i] != "pull_request") only_pull_request = 0
          }
        }
        for (i = 1; i <= triggers; i++) {
          if (quiet(name[i], filter[i])) continue
          reached = reached " " name[i] (filter[i] == "" ? "" : " (" filter[i] ")")
          if (name[i] != "pull_request") only_pull_request = 0
        }
        if (!triggers && inline == "") unread("what starts it")
        if (reached == "") exit exit_status
        if (!jobs) unread("its jobs")
        for (i = 1; i <= steps; i++) if (!elsewhere(step_if[i])) steps_of[of_job[i]]++
        for (i = 1; i <= steps; i++) has_steps[of_job[i]] = 1
        print workflow " on" reached
        for (i = 1; i <= jobs; i++) {
          if (elsewhere(job_if[i])) continue
          if (!(i in uses) && !(i in has_steps)) unread("the steps of the job " job[i])
          printf "%s %s: %s%s\n", workflow, job[i], (i in uses ? "uses " uses[i] : steps_of[i] + 0),
            (matrix[i] == "" ? "" : ", " matrix[i])
        }
        exit exit_status
      }
    ' "$file" || failed=1
  done
  return "$failed"
}

if [ "$check" = 0 ]; then
  runs
  exit
fi
now=$(runs)
if ! difference=$(diff "$list" <(printf '%s\n' "$now")); then
  printf '%s\n' "$difference"
  cat <<MESSAGE
::error file=$list::What a pull request runs has changed. It grows only when the owner asks for it: \
a feature brings a test of its crate, which the jobs already there pick up, and what fits no test \
goes into a job of the full lane or of a nightly workflow (docs/agents/tooling.md). When the owner \
asked, or the list became shorter: tools/pull-request-runs.sh > $list
MESSAGE
  exit 1
fi
