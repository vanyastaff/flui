#!/usr/bin/env bash
# The cases of tools/main-runs.sh, run by CI's `checks` job: a schedule and a notification run on main
# alone, after the merge, so nothing else tries them before it.
set -uo pipefail

main_runs="$(cd "$(dirname "$0")" && pwd)/main-runs.sh"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
failed=0

# A `gh api <path> --jq <filter>` that reads <path>, its query left out, from the files below; one that
# is missing fails, as a refused call does.
mkdir "$tmp/bin"
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
path=${2%%\?*}
[ "$1 $3" = "api --jq" ] && [ -f "$FILES/${path//\//_}" ] && jq -r "$4" "$FILES/${path//\//_}"
STUB
chmod +x "$tmp/bin/gh"

export GITHUB_REPOSITORY=o/r GITHUB_SERVER_URL=https://h GITHUB_SHA=X GITHUB_RUN_ID=50 FILES="$tmp"
runs="$tmp/repos_o_r_actions_workflows_ci.yml_runs"
head="$tmp/repos_o_r_commits_main"

# expect <case> <output> <arguments...>
expect() {
  local case=$1 want=$2 got
  shift 2
  got=$(PATH="$tmp/bin:$PATH" "$main_runs" "$@" 2> /dev/null) || got="fails"
  if [ "$got" != "$want" ]; then
    printf '::error file=tools/main-runs.test.sh::%s: expected [%s], got [%s]\n' "$case" "$want" "$got"
    failed=1
  fi
}

# given <event>:<id>:<commit>:<lane>[:<conclusion>[:<branch>]]...: the runs, newest first, and their jobs
given() {
  local run event id sha lane conclusion branch list=
  rm -f "$tmp"/repos_o_r_actions_runs_*
  for run in "$@"; do
    IFS=: read -r event id sha lane conclusion branch <<< "$run"
    conclusion=${conclusion:-success}
    list+="${list:+,}{\"event\":\"$event\",\"id\":$id,\"head_sha\":\"$sha\",\"head_branch\":\"${branch:-main}\""
    list+=",\"html_url\":\"u$id\",\"conclusion\":\"$conclusion\""
    list+=",\"status\":\"$([ "$conclusion" = running ] && echo in_progress || echo completed)\"}"
    printf '{"jobs":[{"name":"ci","conclusion":"success"},{"name":"miri","conclusion":"%s"}]}' \
      "$([ "$lane" = full ] && echo success || echo skipped)" > "$tmp/repos_o_r_actions_runs_${id}_jobs"
  done
  printf '{"workflow_runs":[%s]}' "$list" > "$runs"
}

given
expect "no run over the commit" "" passed
given push:3:X:wide
expect "a merge's run is no full lane" "" passed
given schedule:4:W:full schedule:3:X:full push:2:X:wide schedule:1:V:full
expect "a scheduled full lane" "u3" passed
given workflow_dispatch:3:X:full
expect "one started by hand" "u3" passed
given workflow_dispatch:3:X:full:success:topic
expect "one started by hand on another branch" "" passed
given schedule:5:X:none schedule:4:X:none schedule:3:X:full
expect "the pass behind the runs that took none" "u3" passed
given schedule:5:X:none schedule:4:X:none
expect "runs that took none alone" "" passed
given schedule:4:X:full schedule:3:X:full
expect "two of them" "u4" passed
given schedule:5:X:none workflow_dispatch:4:X:full:failure schedule:3:X:full
expect "one that failed after a pass" "" passed
given schedule:5:X:none schedule:4:X:none:failure schedule:3:X:full
expect "one that failed before the jobs only it has, after a pass" "" passed
given schedule:4:X:full schedule:3:X:full:failure
expect "a pass after one that failed" "u4" passed
given workflow_dispatch:4:X:full:running schedule:3:X:full
expect "a pass while another runs" "u3" passed
rm "$tmp/repos_o_r_actions_runs_3_jobs"
expect "the jobs of a run that cannot be read" "fails" passed
rm "$runs"
expect "runs that cannot be read" "fails" passed

# verdict <case> <event> <result> <attempt> <main's head> <output>
verdict() {
  if [ "$5" = - ]; then rm -f "$head"; else printf '{"sha":"%s"}' "$5" > "$head"; fi
  GITHUB_EVENT_NAME=$2 GITHUB_RUN_ATTEMPT=$4 expect "$1" "$6" verdict "$3"
}
merge=$'title=CI is red on main\noutcome=%s\nclosing=merge or full lane'
full=$'title=The full lane is red on main\noutcome=%s\nclosing=full lane'
says() { printf "$1" "$2"; [ -z "${3:-}" ] || printf '\n%s' "$3"; }
since() { echo "merged=Merged since the last green one: https://h/o/r/compare/$1...X"; }

given
verdict "a green merge" push success 1 X "$(says "$merge" success)"
verdict "a green merge that another followed" push success 1 Y "$(says "$merge" success)"
verdict "a green full lane" schedule success 1 X "$(says "$full" success 'also_closes=CI is red on main')"
verdict "a green one by hand" workflow_dispatch success 1 X "$(says "$full" success 'also_closes=CI is red on main')"
verdict "a green full lane, a merge after it" schedule success 1 Y "$(says "$full" success)"
verdict "a green full lane, main's head unread" schedule success 1 - "$(says "$full" success)"
verdict "a red full lane" schedule failure 1 X "$(says "$full" failure)"
verdict "a merge run again at main's head" push success 2 X "$(says "$merge" success)"
verdict "a merge run again behind it" push success 2 Y "$(says "$merge" stale)"
verdict "a red one run again behind it" schedule failure 2 Y "$(says "$full" stale)"

given schedule:60:Z:full push:55:Y:wide pull_request:49:F:wide push:49:T:wide:failure \
  schedule:49:S:full:failure workflow_dispatch:49:R:full:success:topic push:48:X:wide push:47:W:wide \
  schedule:46:V:full workflow_dispatch:45:U:full
verdict "the merges since a green merge" push failure 1 X "$(says "$merge" failure "$(since W)")"
verdict "the merges since a green full lane" schedule failure 1 X "$(says "$full" failure "$(since V)")"
given schedule:46:V:full
verdict "a full lane is a green merge too" push failure 1 X "$(says "$merge" failure "$(since V)")"
rm "$runs"
verdict "green runs that cannot be read" push failure 1 X "$(says "$merge" failure)"
exit "$failed"
