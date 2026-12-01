#!/usr/bin/env bash
# A PreToolUse hook (.claude/settings.json) that hands two steps of AGENTS.md back to the agent
# before they reach CI or a person. It runs no model and costs no tokens.
#
#   - `git push` while `cargo fmt --all --check` fails in the repository being pushed;
#   - a pull request created (a POST to `repos/<owner>/<repo>/pulls`, or a GitHub MCP
#     `create_pull_request`) whose body has no `## Preflight` or no `## Review` section, the two
#     sections AGENTS.md "Before each push" and "Before a merge" fill. A draft is let through: the
#     project opens drafts early, before the preflight has run.
#
# Exit 2 refuses the call and its stderr goes back to the agent as the reason; exit 0 lets it run.
# The hook reads the call from stdin as Claude Code sends it (`tool_name`, `tool_input`). Without
# jq it reads the raw JSON, whose escaping leaves every pattern below intact.
set -uo pipefail

input=$(cat)
if command -v jq >/dev/null 2>&1; then
  tool=$(jq -r '.tool_name // empty' <<< "$input")
  cmd=$(jq -r '.tool_input.command // empty' <<< "$input")
  mcp_body=$(jq -r '.tool_input.body // empty' <<< "$input")
  mcp_draft=$(jq -r '.tool_input.draft // false' <<< "$input")
else
  tool=$(grep -oE '"tool_name" *: *"[^"]*"' <<< "$input" | sed 's/.*"\([^"]*\)"$/\1/')
  cmd=$input
  mcp_body=$input
  mcp_draft=$(grep -qE '"draft" *: *true' <<< "$input" && echo true || echo false)
fi

refuse() {
  echo "pr-gate (.claude/hooks/pr-gate.sh): $1" >&2
  exit 2
}

# The sections a pull request body needs; $1 is the body text, $2 whether it is a draft.
check_body() {
  [ "$2" = true ] && return 0
  local missing=()
  grep -q '## Preflight' <<< "$1" || missing+=('## Preflight')
  grep -q '## Review' <<< "$1" || missing+=('## Review')
  [ ${#missing[@]} -eq 0 ] && return 0
  local names="${missing[0]}"
  [ ${#missing[@]} -eq 2 ] && names+=" or ${missing[1]}"
  refuse "the pull request body has no $names section. Run tools/preflight.sh and put its report under ## Preflight with an answer under each line, and write ## Review as AGENTS.md \"Before a merge\" sets out (a section saying the review is to follow is fine), or open it as a draft (draft=true)."
}

case "$tool" in
  *create_pull_request) check_body "$mcp_body" "$mcp_draft"; exit 0 ;;
  Bash) ;;
  *) exit 0 ;;
esac

# A push, outside a dry run and a branch deletion.
if grep -qE '(^|[;&|(]|[[:space:]])git([[:space:]]+-[cC][[:space:]]+[^[:space:]]+)*[[:space:]]+push([[:space:]]|$)' <<< "$cmd" \
  && ! grep -qE '[[:space:]](--dry-run|-n|--delete|-d)([[:space:]]|$)' <<< "$cmd"; then
  dir=$(grep -oE 'git[[:space:]]+-C[[:space:]]+[^[:space:];&|]+' <<< "$cmd" | head -1 | awk '{print $3}')
  root=$(git -C "${dir:-.}" rev-parse --show-toplevel 2>/dev/null) || exit 0
  if [ -f "$root/Cargo.toml" ] && command -v cargo >/dev/null 2>&1; then
    if ! out=$(cd "$root" && cargo fmt --all --check 2>&1); then
      files=$(grep -oE '^Diff in [^:]+' <<< "$out" | sed 's/^Diff in //' | sort -u | head -10)
      refuse "cargo fmt --all --check fails in $root. Run cargo fmt --all, commit, then push. Files: ${files:-see cargo fmt --all --check}"
    fi
  fi
  exit 0
fi

# A pull request created through the REST API: a POST, explicit or implied by a field, to the
# pulls collection (not `pulls/<n>`, which reads or edits one).
if grep -qE 'gh[[:space:]]+api' <<< "$cmd" \
  && grep -qE 'repos/[^/[:space:]]+/[^/[:space:]]+/pulls(["'"'"'[:space:]]|$)' <<< "$cmd" \
  && ! grep -qE '(-X|--method)[[:space:]]*(GET|PATCH)' <<< "$cmd" \
  && grep -qE '(-X|--method)[[:space:]]*POST|[[:space:]](-f|-F|--field|--raw-field|--input)[[:space:]=]' <<< "$cmd"; then
  body=$cmd
  # Files the call reads its fields from: `-F body=@file` and `--input file`.
  while IFS= read -r file; do
    [ -n "$file" ] && [ -f "$file" ] && body+=$'\n'$(cat "$file")
  done < <( { grep -oE '=@[^[:space:]"'"'"'\\]+' <<< "$cmd" | sed 's/^=@//'
              grep -oE -- '--input[[:space:]=]+[^[:space:]"'"'"'\\]+' <<< "$cmd" | sed -E 's/^--input[[:space:]=]+//'; } )
  draft=false
  grep -qE 'draft=true|"draft"[[:space:]]*:[[:space:]]*true' <<< "$body" && draft=true
  check_body "$body" "$draft"
fi
exit 0
