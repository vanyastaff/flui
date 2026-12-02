#!/usr/bin/env bash
# A PreToolUse hook (.claude/settings.json) that hands two steps of AGENTS.md back to the agent
# before they reach CI or a person. It runs no model and costs no tokens.
#
#   - `git push` while `cargo fmt --all --check` reports unformatted files in the repository the
#     push runs in (its `-C` directory, or the last `cd` before it, or the session's directory);
#   - a pull request created (a POST to `repos/<owner>/<repo>/pulls`, `gh pr create`, a GraphQL
#     `createPullRequest`, or a GitHub MCP `create_pull_request`) whose body has no
#     `## Preflight` or no `## Review` heading, the two sections AGENTS.md "Before each push" and
#     "Before a merge" fill. A draft passes: the project opens drafts early, before the preflight.
#
# Exit 2 refuses the call and its stderr goes back to the agent as the reason; exit 0 lets it run.
# The hook reads the call from stdin as Claude Code sends it (`tool_name`, `tool_input`), with jq
# where it is installed and with sed on the raw JSON where it is not (Git Bash on Windows).
# A command is read as shell segments split at `;`, `&&`, `||`, `|` and newlines; a push or a
# `gh` call hidden inside `bash -c '…'` or a quoted string is not seen.
set -uo pipefail

input=$(cat)

# One string field of the call's JSON, unescaped.
field() {
  if command -v jq >/dev/null 2>&1; then
    jq -r --arg k "$1" '.[$k] // .tool_input[$k] // empty | tostring' <<< "$input"
  else
    tr -d '\n' <<< "$input" \
      | sed -n 's/.*"'"$1"'"[[:space:]]*:[[:space:]]*\("\(\([^"\\]\|\\.\)*\)"\|\(true\|false\)\).*/\1/p' \
      | sed 's/^"//; s/"$//; s/\\n/\n/g; s/\\t/\t/g; s/\\"/"/g; s/\\\\/\\/g'
  fi
}

refuse() {
  echo "pr-gate (.claude/hooks/pr-gate.sh): $1" >&2
  exit 2
}

# The headings a pull request body needs; $1 is the body text, $2 whether it is a draft.
check_body() {
  [ "$2" = true ] && return 0
  local missing=() names
  grep -qE '(^|[^#])## Preflight([^[:alnum:]]|$)' <<< "$1" || missing+=('## Preflight')
  grep -qE '(^|[^#])## Review([^[:alnum:]]|$)' <<< "$1" || missing+=('## Review')
  [ ${#missing[@]} -eq 0 ] && return 0
  names="${missing[0]}"
  [ ${#missing[@]} -eq 2 ] && names+=" or ${missing[1]}"
  refuse "the pull request body has no $names section. Run tools/preflight.sh and put its report under ## Preflight with an answer under each line, and write ## Review as AGENTS.md \"Before a merge\" sets out (a section saying the review is to follow is fine), or open it as a draft."
}

# A path as the shell would read it: quotes taken off, a leading ~ expanded.
unquote() {
  local p=$1
  p=${p#\"}; p=${p%\"}; p=${p#\'}; p=${p%\'}
  [[ "$p" == "~"* ]] && p="$HOME${p#\~}"
  printf '%s' "$p"
}

tool=$(field tool_name)
case "$tool" in
  *create_pull_request) check_body "$(field body)" "$(field draft)"; exit 0 ;;
  Bash) ;;
  *) exit 0 ;;
esac

cmd=$(field command)
[ -n "$cmd" ] || exit 0

# The command's segments, one per line.
segments=$(sed -E 's/(\&\&|\|\||;|\|)/\n/g' <<< "$cmd" | sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//')

# Files a segment reads a body from: `-F body=@f`, `--input f`, `--body-file f`, `$(cat f)`,
# and stdin fed by `cat f |` or `< f` when the body is `@-`.
body_files() {
  local seg=$1 whole=$2
  grep -oE '=@("[^"]+"|'"'"'[^'"'"']+'"'"'|[^@"'"'"'[:space:]]+)' <<< "$seg" | sed 's/^=@//' | grep -v '^-$'
  grep -oE -- '(--input|--body-file|-F)[[:space:]=]+[^[:space:]]+' <<< "$seg" \
    | sed -E 's/^(--input|--body-file|-F)[[:space:]=]+//' | grep -vE '=|^-$'
  grep -oE '\$\(cat[[:space:]]+[^)]+\)' <<< "$seg" | sed -E 's/^\$\(cat[[:space:]]+//; s/\)$//'
  if grep -qE '=@-([[:space:]]|$)|--input[[:space:]=]+-([[:space:]]|$)' <<< "$seg"; then
    grep -oE '(^|[[:space:]])cat[[:space:]]+[^|[:space:]]+[[:space:]]*\|' <<< "$whole" \
      | sed -E 's/^[[:space:]]*cat[[:space:]]+//; s/[[:space:]]*\|$//'
    grep -oE '<[[:space:]]*[^<>|[:space:]]+' <<< "$seg" | sed -E 's/^<[[:space:]]*//'
  fi
}

# The text of a segment's body: the segment itself and every file it reads one from.
body_text() {
  local seg=$1 text=$1 file
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    file=$(unquote "$file")
    [ -f "$file" ] && text+=$'\n'$(cat "$file")
  done < <(body_files "$seg" "$cmd")
  printf '%s' "$text"
}

dir=.
while IFS= read -r seg; do
  # `cd <dir>` moves the directory a later push in the command runs in.
  if [[ "$seg" =~ ^cd[[:space:]]+(.+)$ ]]; then
    target=$(unquote "${BASH_REMATCH[1]}")
    if [[ "$target" == /* ]]; then dir=$target; else dir="$dir/$target"; fi
    continue
  fi

  # A push: the segment starts with git, global options before `push`.
  if [[ "$seg" =~ ^git(([[:space:]]+-[cC][[:space:]]+(\"[^\"]*\"|\'[^\']*\'|[^[:space:]]+))*)[[:space:]]+push([[:space:]]|$) ]]; then
    opts=${BASH_REMATCH[1]}
    if grep -qE '[[:space:]](--dry-run|-n|--delete|-d)([[:space:]]|$)' <<< "${seg#*push}"; then
      continue
    fi
    pushdir=$dir
    if [[ "$opts" =~ -C[[:space:]]+(\"[^\"]*\"|\'[^\']*\'|[^[:space:]]+) ]]; then
      c=$(unquote "${BASH_REMATCH[1]}")
      if [[ "$c" == /* ]]; then pushdir=$c; else pushdir="$dir/$c"; fi
    fi
    root=$(git -C "$pushdir" rev-parse --show-toplevel 2>/dev/null) || continue
    [ -f "$root/Cargo.toml" ] && command -v cargo >/dev/null 2>&1 || continue
    out=$(cd "$root" && cargo fmt --all --check 2>&1)
    status=$?
    # Exit 1 with a diff is unformatted code; anything else (no rustfmt, a broken manifest) is
    # not this hook's to judge.
    if [ "$status" -ne 0 ] && grep -q '^Diff in ' <<< "$out"; then
      files=$(grep -E '^Diff in ' <<< "$out" \
        | sed -E 's/^Diff in //; s/( at line [0-9]+)?:([0-9]+:)?$//' | sort -u | head -10 | tr '\n' ' ')
      refuse "cargo fmt --all --check finds unformatted files in $root. Run cargo fmt --all, commit, then push. Files: $files"
    fi
    continue
  fi

  # `gh pr create`, unless it is a draft.
  if [[ "$seg" =~ ^gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$) ]]; then
    draft=false
    grep -qE '[[:space:]](--draft|-d)([[:space:]]|$)' <<< "$seg" && draft=true
    check_body "$(body_text "$seg")" "$draft"
    continue
  fi

  [[ "$seg" =~ ^gh[[:space:]]+api([[:space:]]|$) ]] || continue
  body=$(body_text "$seg")

  # A GraphQL `createPullRequest`.
  if grep -qE '[[:space:]]graphql([[:space:]]|$)' <<< "$seg" && grep -q 'createPullRequest' <<< "$body"; then
    draft=false
    grep -qE 'draft[[:space:]]*:[[:space:]]*true' <<< "$body" && draft=true
    check_body "$body" "$draft"
    continue
  fi

  # A POST, explicit or implied by a field, to the pulls collection (not `pulls/<n>`).
  if grep -qE "repos/[^/[:space:]]+/[^/[:space:]]+/pulls([\"'[:space:]?]|$)" <<< "$seg" \
    && ! grep -qE '(-X|--method)[[:space:]=]*(GET|PATCH|PUT|DELETE)' <<< "$seg" \
    && grep -qE '(-X|--method)[[:space:]=]*POST|[[:space:]](-f|-F|--field|--raw-field|--input)[[:space:]=]' <<< "$seg"; then
    draft=false
    grep -qE '(-f|-F|--field|--raw-field)[[:space:]=]+draft=true' <<< "$seg" && draft=true
    grep -qE '"draft"[[:space:]]*:[[:space:]]*true' <<< "${body#"$seg"}" && draft=true
    check_body "$body" "$draft"
  fi
done <<< "$segments"
exit 0
