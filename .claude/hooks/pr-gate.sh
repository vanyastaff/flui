#!/usr/bin/env bash
# A PreToolUse hook (.claude/settings.json) that hands two steps of AGENTS.md back to the agent
# before they reach CI or a person. It runs no model and costs no tokens.
#
#   - `git push` while `cargo fmt --all --check` reports unformatted files or `tools/prose-check.sh`
#     fails against `origin/main` in the repository the push runs in (its `-C` directory, or the
#     last `cd` before it, or the session's directory);
#   - a pull request created or its body edited (`repos/<owner>/<repo>/pulls`, `gh pr create`,
#     `gh pr edit`, GraphQL `createPullRequest`/`updatePullRequest`, or GitHub MCP
#     `create_pull_request`/`update_pull_request`) whose body lacks `## Preflight` or `## Review`,
#     or whose `## Review` names neither `Reviewed at <sha>` nor an explicit placeholder/exemption
#     (`To follow`, `Independent read unavailable:`, or a `docs`-lane skip). A draft passes.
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

# The headings and review evidence a pull request body needs; $1 is the body text, $2 whether it is a draft.
check_body() {
  [ "$2" = true ] && return 0
  local missing=() names review_sec
  grep -qE '(^|[^#])## Preflight([^[:alnum:]]|$)' <<< "$1" || missing+=('## Preflight')
  grep -qE '(^|[^#])## Review([^[:alnum:]]|$)' <<< "$1" || missing+=('## Review')
  if [ ${#missing[@]} -gt 0 ]; then
    names="${missing[0]}"
    [ ${#missing[@]} -eq 2 ] && names+=" or ${missing[1]}"
    refuse "the pull request body has no $names section. Run tools/preflight.sh and put its report under ## Preflight with an answer under each line, and write ## Review as AGENTS.md \"Before a merge\" sets out (a section saying the review is to follow is fine), or open it as a draft."
  fi
  review_sec=$(awk '
    {
      line = $0
      if (!in_rev) {
        if (match(line, /(^|[^#])## Review([^[:alnum:]]|$)/)) {
          in_rev = 1
          line = substr(line, RSTART + RLENGTH)
        } else {
          next
        }
      }
      if (match(line, /(^|[^#])## [A-Za-z]/)) {
        print substr(line, 1, RSTART - 1)
        exit
      }
      print line
    }
  ' <<< "$1")
  if ! grep -qiE 'reviewed at `?([0-9a-f]{7,40})`?|independent read unavailable:|to follow|pending|docs(-only| lane)|skips the step' <<< "$review_sec"; then
    refuse "the ## Review section names no reviewed commit (write \"Reviewed at \`<sha>\`\" from AGENTS.md \"Before a merge\", \"To follow.\" while the read is starting, \"Independent read unavailable: <reason>\", or note a docs-lane skip), or open it as a draft."
  fi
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
  *update_pull_request)
    mcp_body=$(field body)
    [ -n "$mcp_body" ] && check_body "$mcp_body" "$(field draft)"
    exit 0
    ;;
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
    if [ -f "$root/Cargo.toml" ] && command -v cargo >/dev/null 2>&1; then
      out=$(cd "$root" && cargo fmt --all --check 2>&1)
      status=$?
      # Exit 1 with a diff is unformatted code; anything else (no rustfmt, a broken manifest) is
      # not this hook's to judge.
      if [ "$status" -ne 0 ] && grep -q '^Diff in ' <<< "$out"; then
        files=$(grep -E '^Diff in ' <<< "$out" \
          | sed -E 's/^Diff in //; s/( at line [0-9]+)?:([0-9]+:)?$//' | sort -u | head -10 | tr '\n' ' ')
        refuse "cargo fmt --all --check finds unformatted files in $root. Run cargo fmt --all, commit, then push. Files: $files"
      fi
    fi
    if [ -f "$root/tools/prose-check.sh" ] && git -C "$root" rev-parse --verify -q origin/main >/dev/null 2>&1; then
      pbase=$(git -C "$root" merge-base origin/main HEAD 2>/dev/null || true)
      if [ -n "$pbase" ]; then
        pout=$(cd "$root" && bash tools/prose-check.sh "$pbase" 2>&1)
        pstatus=$?
        if [ "$pstatus" -ne 0 ]; then
          refuse "tools/prose-check.sh failed in $root: $(head -3 <<< "$pout" | tr '\n' ' ')"
        fi
      fi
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

  # `gh pr edit` when it replaces the body (`--body`, `-b`, `--body-file`, `-F`).
  if [[ "$seg" =~ ^gh[[:space:]]+pr[[:space:]]+edit([[:space:]]|$) ]]; then
    if grep -qE '[[:space:]](--body|--body-file|-b|-F)([[:space:]=]|$)' <<< "$seg"; then
      check_body "$(body_text "$seg")" false
    fi
    continue
  fi

  [[ "$seg" =~ ^gh[[:space:]]+api([[:space:]]|$) ]] || continue
  body=$(body_text "$seg")

  # A GraphQL `createPullRequest` or `updatePullRequest` carrying `body:`.
  if grep -qE '[[:space:]]graphql([[:space:]]|$)' <<< "$seg"; then
    if grep -q 'createPullRequest' <<< "$body"; then
      draft=false
      grep -qE 'draft[[:space:]]*:[[:space:]]*true' <<< "$body" && draft=true
      check_body "$body" "$draft"
      continue
    fi
    if grep -q 'updatePullRequest' <<< "$body" && grep -qE 'body[[:space:]]*:' <<< "$body"; then
      check_body "$body" false
      continue
    fi
  fi

  # A PATCH/POST updating an existing pull request's body (`repos/<owner>/<repo>/pulls/<n>`).
  if grep -qE "repos/[^/[:space:]]+/[^/[:space:]]+/pulls/[0-9]+([\"'[:space:]?]|$)" <<< "$seg" \
    && ! grep -qE '(-X|--method)[[:space:]=]*(GET|DELETE)' <<< "$seg"; then
    if grep -qE '(-f|-F|--field|--raw-field)[[:space:]=]+body=' <<< "$seg" \
      || { grep -qE '[[:space:]]--input([[:space:]=]|$)' <<< "$seg" && grep -qE '"body"[[:space:]]*:' <<< "${body#"$seg"}"; }; then
      draft=false
      grep -qE '(-f|-F|--field|--raw-field)[[:space:]=]+draft=true' <<< "$seg" && draft=true
      grep -qE '"draft"[[:space:]]*:[[:space:]]*true' <<< "${body#"$seg"}" && draft=true
      check_body "$body" "$draft"
      continue
    fi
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
