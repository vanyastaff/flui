#!/usr/bin/env bash
# A PreToolUse hook (.claude/settings.json) that hands two steps of AGENTS.md back to the agent
# before they reach CI or a person. It runs no model and costs no tokens.
#
#   - `git push` while `cargo fmt --all --check` reports unformatted files in the working tree or
#     `tools/prose-check.sh` fails on committed `HEAD` against `origin/main` in the repository the
#     push runs in (its `-C` directory, or the last `cd` before it, or the session's directory);
#   - a pull request created or its body updated (`repos/<owner>/<repo>/pulls`, `gh pr create`,
#     `gh pr edit`, GraphQL `createPullRequest`/`updatePullRequest`, or GitHub MCP
#     `create_pull_request`/`update_pull_request`) whose body lacks `## Preflight` or `## Review`,
#     or whose `## Review` names neither `Read (change|design) at <sha>` / `Reviewed at <sha>` nor
#     an explicit `To follow.`, `Independent read unavailable:`, or `Documentation only` line.
#     A draft passes when `draft` is set on the call.
#
# Exit 2 refuses the call and its stderr goes back to the agent as the reason; exit 0 lets it run.
# The hook reads the call from stdin as Claude Code sends it (`tool_name`, `tool_input`), with jq
# where it is installed and with awk on the raw JSON where it is not (Git Bash on Windows).
# A push or a `gh` call hidden inside `bash -c '…'` is not seen.
set -uo pipefail

input=$(cat)

# Extract string/boolean JSON field $1 (top-level or inside tool_input), stripping CR.
# Mode "has" exits 0 when key $1 is present and non-null, 1 otherwise; mode "get" prints its value.
json_query() {
  local mode=$1 key=$2
  if [ "${PR_GATE_NO_JQ:-0}" != 1 ] && command -v jq >/dev/null 2>&1; then
    if [ "$mode" = has ]; then
      jq -e --arg k "$key" '(.[$k] // .tool_input[$k]) != null' >/dev/null 2>&1 <<< "$input"
      return $?
    fi
    jq -r --arg k "$key" '.[$k] // .tool_input[$k] // empty | tostring' <<< "$input" | tr -d '\r'
  else
    awk -v mode="$mode" -v key="$key" '
      BEGIN { RS = "\x01"; found = 0; val = "" }
      {
        s = $0
        pat = "\"" key "\"[[:space:]]*:[[:space:]]*"
        while (match(s, pat)) {
          rest = substr(s, RSTART + RLENGTH)
          c = substr(rest, 1, 1)
          if (c == "\"") {
            found = 1; val = ""; i = 2; n = length(rest)
            while (i <= n) {
              ch = substr(rest, i, 1)
              if (ch == "\\") {
                nx = substr(rest, i + 1, 1)
                if (nx == "n") val = val "\n"
                else if (nx == "t") val = val "\t"
                else if (nx == "r") { }
                else val = val nx
                i += 2
              } else if (ch == "\"") {
                break
              } else {
                if (ch != "\r") val = val ch
                i++
              }
            }
            break
          } else if (match(rest, /^(true|false)/)) {
            found = 1; val = substr(rest, RSTART, RLENGTH); break
          } else if (match(rest, /^null([^[:alnum:]_]|$)/)) {
            s = substr(s, RSTART + RLENGTH)
          } else {
            s = substr(s, RSTART + RLENGTH)
          }
        }
      }
      END {
        if (mode == "has") exit (found ? 0 : 1)
        if (found) printf "%s", val
      }
    ' <<< "$input"
  fi
}

field() { json_query get "$1"; }
has_field() { json_query has "$1"; }

refuse() {
  echo "pr-gate (.claude/hooks/pr-gate.sh): $1" >&2
  exit 2
}

is_abs() {
  [[ "$1" == /* || "$1" =~ ^[A-Za-z]:[/\\] ]]
}

# The headings and review evidence a pull request body needs; $1 is the body text, $2 whether it is a draft.
check_body() {
  [ "$2" = true ] && return 0
  local text=${1//$'\r'/} missing=() names review_sec
  if [[ "$text" == *$'\n'* ]]; then
    # Multi-line body: match real H2 headings at column 0 outside fenced code blocks.
    read -r has_pre has_rev < <(awk '
      BEGIN { pre = 0; rev = 0; fence = "" }
      /^ {0,3}(```|~~~)/ {
        mark = substr($0, 1, 3)
        gsub(/^ +/, "", mark)
        if (fence == "") fence = substr($0, match($0, /(`|~){3}/), 3)
        else if (index($0, fence) > 0) fence = ""
        next
      }
      fence != "" { next }
      /^## Preflight([[:space:]]|$)/ { pre = 1 }
      /^## Review([[:space:]]|$)/ { rev = 1 }
      END { printf "%d %d\n", pre, rev }
    ' <<< "$text")
    [ "$has_pre" = 1 ] || missing+=('## Preflight')
    [ "$has_rev" = 1 ] || missing+=('## Review')
  else
    # Single-line inline body: strip backtick code spans first so `## Review` in prose does not match.
    local stripped
    stripped=$(sed -E 's/`[^`]*`//g' <<< "$text")
    grep -qE '(^|[^#])## Preflight([^[:alnum:]]|$)' <<< "$stripped" || missing+=('## Preflight')
    grep -qE '(^|[^#])## Review([^[:alnum:]]|$)' <<< "$stripped" || missing+=('## Review')
  fi
  if [ ${#missing[@]} -gt 0 ]; then
    names="${missing[0]}"
    [ ${#missing[@]} -eq 2 ] && names+=" or ${missing[1]}"
    refuse "the pull request body has no $names section. Run tools/preflight.sh and put its report under ## Preflight with an answer under each line, and write ## Review as AGENTS.md \"Before a merge\" sets out (a section saying \"To follow.\" is fine while the read runs), or open it as a draft."
  fi

  if [[ "$text" == *$'\n'* ]]; then
    review_sec=$(awk '
      BEGIN { in_rev = 0; fence = "" }
      /^ {0,3}(```|~~~)/ {
        tok = substr($0, match($0, /(`|~){3}/), 3)
        if (fence == "") fence = tok
        else if (tok == fence) fence = ""
        if (in_rev) print
        next
      }
      fence == "" && /^## Review([[:space:]]|$)/ { in_rev = 1; next }
      fence == "" && in_rev && /^## [^#]/ { exit }
      in_rev { print }
    ' <<< "$text")
  else
    review_sec=$(sed -E 's/`[^`]*`//g' <<< "$text" | awk '
      {
        if (match($0, /(^|[^#])## Review([^[:alnum:]]|$)/)) {
          rest = substr($0, RSTART + RLENGTH)
          if (match(rest, /(^|[^#])## [^#]/)) rest = substr(rest, 1, RSTART - 1)
          print rest
        }
      }
    ')
  fi

  if grep -qiE '(read \((change|design)\)|reviewed) at `?[0-9a-f]{7,40}`?|independent read unavailable:' <<< "$review_sec"; then
    return 0
  fi
  if grep -qiE '^[[:space:]]*((review )?to follow|documentation only|docs(-only| lane))\.?[[:space:]]*$' <<< "$review_sec"; then
    return 0
  fi
  refuse "the ## Review section names no reviewed commit (write \"Read (change) at <sha>\" / \"Reviewed at \`<sha>\`\" from AGENTS.md \"Before a merge\", \"To follow.\" on its own line while the read runs, \"Independent read unavailable: <reason>\", or \"Documentation only\" for a docs-lane PR), or open it as a draft."
}

# A path as the shell would read it: outer quotes taken off, a leading ~ expanded.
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
    if has_field body; then
      check_body "$(field body)" "$(field draft)"
    fi
    exit 0
    ;;
  Bash) ;;
  *) exit 0 ;;
esac

cmd=$(field command)
[ -n "$cmd" ] || exit 0

# Split $cmd into NUL/RS-delimited shell segments on unquoted `&&`, `||`, `;`, `|`, and newlines,
# folding unquoted `\<newline>` continuations while keeping quoted strings intact.
split_segments() {
  awk '
    BEGIN { RS = "\x01"; sq = 0; dq = 0; buf = "" }
    {
      s = $0; n = length(s); i = 1
      while (i <= n) {
        c = substr(s, i, 1)
        nx = (i < n) ? substr(s, i + 1, 1) : ""
        if (sq) {
          buf = buf c
          if (c == "'"'"'") sq = 0
          i++
        } else if (dq) {
          if (c == "\\" && nx == "\n") {
            i += 2
          } else if (c == "\\" && nx != "") {
            buf = buf c nx; i += 2
          } else {
            buf = buf c
            if (c == "\"") dq = 0
            i++
          }
        } else {
          if (c == "\\" && nx == "\n") {
            buf = buf " "; i += 2
          } else if (c == "\\" && nx != "") {
            buf = buf c nx; i += 2
          } else if (c == "'"'"'") {
            sq = 1; buf = buf c; i++
          } else if (c == "\"") {
            dq = 1; buf = buf c; i++
          } else if ((c == "&" && nx == "&") || (c == "|" && nx == "|")) {
            printf "%s\x1e", buf; buf = ""; i += 2
          } else if (c == ";" || c == "|" || c == "\n") {
            printf "%s\x1e", buf; buf = ""; i++
          } else {
            buf = buf c; i++
          }
        }
      }
      printf "%s\x1e", buf
    }
  ' <<< "$1"
}

# Strip quoted literals from a segment so option detection never matches text inside `--title "..."`.
strip_quoted() {
  awk '
    BEGIN { RS = "\x01"; sq = 0; dq = 0 }
    {
      s = $0; n = length(s); i = 1
      while (i <= n) {
        c = substr(s, i, 1); nx = (i < n) ? substr(s, i + 1, 1) : ""
        if (sq) { if (c == "'"'"'") { sq = 0; printf "Q" }; i++ }
        else if (dq) { if (c == "\\" && nx != "") i += 2; else { if (c == "\"") { dq = 0; printf "Q" }; i++ } }
        else if (c == "'"'"'") { sq = 1; i++ }
        else if (c == "\"") { dq = 1; i++ }
        else { printf "%s", c; i++ }
      }
    }
  ' <<< "$1"
}

# Files a segment reads a body from: `-F body=@f`, `--input f`, `--body-file f`, `-F f`, `$(cat f)`,
# and stdin fed by `cat f |` or `< f` when the body is `@-` or `-`.
body_files() {
  local seg=$1 whole=$2
  grep -oE '=@("[^"]+"|'"'"'[^'"'"']+'"'"'|[^@"'"'"'[:space:]]+)' <<< "$seg" | sed 's/^=@//' | grep -v '^-$'
  grep -oE -- '(--input|--body-file|-F)[[:space:]=]+("[^"]+"|'"'"'[^'"'"']+'"'"'|[^[:space:]]+)' <<< "$seg" \
    | sed -E 's/^(--input|--body-file|-F)[[:space:]=]+//' | grep -vE '^["'"'"']?[A-Za-z0-9_]+=' | grep -v '^-$'
  grep -oE '\$\(cat[[:space:]]+("[^"]+"|'"'"'[^'"'"']+'"'"'|[^)]+)\)' <<< "$seg" \
    | sed -E 's/^\$\(cat[[:space:]]+//; s/\)$//'
  if grep -qE '=@-([\"'"'"'[:space:]]|$)|(--input|--body-file|-F)[[:space:]=]+-([[:space:]]|$)' <<< "$seg"; then
    grep -oE '(^|[[:space:]])cat[[:space:]]+("[^"]+"|'"'"'[^'"'"']+'"'"'|[^|[:space:]]+)[[:space:]]*\|' <<< "$whole" \
      | sed -E 's/^[[:space:]]*cat[[:space:]]+//; s/[[:space:]]*\|$//'
    grep -oE '<[[:space:]]*("[^"]+"|'"'"'[^'"'"']+'"'"'|[^<>|[:space:]]+)' <<< "$seg" \
      | sed -E 's/^<[[:space:]]*//'
  fi
}

# Extract inline body argument (`--body ...`, `-b ...`, `-f body=...`) when no body file was read.
inline_arg_body() {
  awk '
    BEGIN { RS = "\x01" }
    {
      s = $0
      if (match(s, /(^|[[:space:]])(--body|-b)([[:space:]=]+)/)) {
        rest = substr(s, RSTART + RLENGTH)
      } else if (match(s, /(^|[[:space:]])(-f|-F|--field|--raw-field)[[:space:]=]+["'"'"']?body=/)) {
        q = substr(s, RSTART + RLENGTH - 6, 1)
        rest = substr(s, RSTART + RLENGTH)
        if (q == "\"" || q == "'"'"'") rest = q rest
      } else {
        printf "%s", s
        exit
      }
      c = substr(rest, 1, 1)
      if (c == "'"'"'") {
        end = index(substr(rest, 2), "'"'"'")
        if (end > 0) printf "%s", substr(rest, 2, end - 1)
        else printf "%s", substr(rest, 2)
      } else if (c == "\"") {
        out = ""; i = 2; n = length(rest)
        while (i <= n) {
          ch = substr(rest, i, 1)
          if (ch == "\\" && i < n) { out = out substr(rest, i + 1, 1); i += 2 }
          else if (ch == "\"") break
          else { out = out ch; i++ }
        }
        printf "%s", out
      } else {
        sub(/[[:space:]].*$/, "", rest)
        printf "%s", rest
      }
    }
  ' <<< "$1"
}

# The text of a segment's body: the referenced file(s) when present, otherwise the inline body.
raw_files_text() {
  local seg=$1 from_files="" got_file=0 file
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    file=$(unquote "$file")
    if [ -f "$file" ]; then
      [ "$got_file" = 1 ] && from_files+=$'\n'
      from_files+=$(cat "$file")
      got_file=1
    fi
  done < <(body_files "$seg" "$cmd")
  [ "$got_file" = 1 ] && printf '%s' "$from_files"
}

body_text() {
  local seg=$1 from_files
  from_files=$(raw_files_text "$seg")
  if [ -n "$from_files" ]; then
    if [[ "$from_files" =~ ^[[:space:]]*\{ ]] && grep -qE '[[:space:]]--input([[:space:]=]|$)' <<< "$seg"; then
      input=$from_files field body
    else
      printf '%s' "$from_files"
    fi
  else
    inline_arg_body "$seg"
  fi
}

trim() {
  local s=$1
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  printf '%s' "$s"
}

dir=.
while IFS= read -r -d $'\x1e' raw_seg; do
  seg=$(trim "$raw_seg")
  [ -n "$seg" ] || continue

  # `cd <dir>` moves the directory a later push in the command runs in.
  if [[ "$seg" =~ ^cd[[:space:]]+(.+)$ ]]; then
    target=$(unquote "$(trim "${BASH_REMATCH[1]}")")
    if is_abs "$target"; then dir=$target; else dir="$dir/$target"; fi
    continue
  fi

  # A push: the segment starts with git, global options before `push`.
  if [[ "$seg" =~ ^git(([[:space:]]+-[cC][[:space:]]+(\"[^\"]*\"|\'[^\']*\'|[^[:space:]]+))*)[[:space:]]+push([[:space:]]|$) ]]; then
    opts=${BASH_REMATCH[1]}
    unq_push=$(strip_quoted "${seg#*push}")
    if grep -qE '(^|[[:space:]])(--dry-run|-n|--delete|-d)([[:space:]]|$)' <<< "$unq_push"; then
      continue
    fi
    pushdir=$dir
    if [[ "$opts" =~ -C[[:space:]]+(\"[^\"]*\"|\'[^\']*\'|[^[:space:]]+) ]]; then
      c=$(unquote "${BASH_REMATCH[1]}")
      if is_abs "$c"; then pushdir=$c; else pushdir="$dir/$c"; fi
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

  unq=$(strip_quoted "$seg")

  # `gh pr create` (or `gh pr new`, optional global flags like `-R owner/repo` before `pr`).
  if [[ "$unq" =~ ^gh([[:space:]]+(-[R]|--repo)([[:space:]=]+[^[:space:]]+))*[[:space:]]+pr[[:space:]]+(create|new)([[:space:]]|$) ]]; then
    draft=false
    grep -qE '[[:space:]](--draft|-d)([[:space:]]|$)' <<< "$unq" && draft=true
    if grep -qE '(--body-file|-F)[[:space:]=]+[^[:space:]]+' <<< "$unq" && ! grep -qE '(--body-file|-F)[[:space:]=]+-([[:space:]]|$)' <<< "$unq"; then
      # If `--body-file` was specified, require the file to have been resolved rather than passing raw CLI text.
      btext=""
      while IFS= read -r file; do
        [ -n "$file" ] || continue
        file=$(unquote "$file")
        [ -f "$file" ] && btext+=$'\n'$(cat "$file")
      done < <(body_files "$seg" "$cmd")
      check_body "$btext" "$draft"
    else
      check_body "$(body_text "$seg")" "$draft"
    fi
    continue
  fi

  # `gh pr edit` when it replaces the body (`--body`, `-b`, `--body-file`, `-F`).
  if [[ "$unq" =~ ^gh([[:space:]]+(-[R]|--repo)([[:space:]=]+[^[:space:]]+))*[[:space:]]+pr[[:space:]]+edit([[:space:]]|$) ]]; then
    if grep -qE '[[:space:]](--body|--body-file|-b|-F)([[:space:]=]|Q|$)' <<< "$unq"; then
      if grep -qE '(--body-file|-F)[[:space:]=]+[^[:space:]]+' <<< "$unq" && ! grep -qE '(--body-file|-F)[[:space:]=]+-([[:space:]]|$)' <<< "$unq"; then
        btext=""
        while IFS= read -r file; do
          [ -n "$file" ] || continue
          file=$(unquote "$file")
          [ -f "$file" ] && btext+=$'\n'$(cat "$file")
        done < <(body_files "$seg" "$cmd")
        check_body "$btext" false
      else
        check_body "$(body_text "$seg")" false
      fi
    fi
    continue
  fi

  [[ "$unq" =~ ^gh[[:space:]]+api([[:space:]]|$) ]] || continue
  raw_files=$(raw_files_text "$seg")
  body=$(body_text "$seg")

  # A GraphQL `createPullRequest` or `updatePullRequest` carrying `body:`.
  if grep -qE '[[:space:]]graphql([[:space:]]|$)' <<< "$unq"; then
    gql_src="$seg"$'\n'"$raw_files"
    if grep -q 'createPullRequest' <<< "$gql_src"; then
      draft=false
      grep -qE 'draft[[:space:]]*:[[:space:]]*true' <<< "$gql_src" && draft=true
      check_body "$gql_src" "$draft"
      continue
    fi
    if grep -q 'updatePullRequest' <<< "$gql_src" && grep -qE 'body[[:space:]]*:' <<< "$gql_src"; then
      check_body "$gql_src" false
      continue
    fi
  fi

  # A PATCH/POST updating an existing pull request's body (`repos/<owner>/<repo>/pulls/<n>`).
  if grep -qE "repos/[^/[:space:]]+/[^/[:space:]]+/pulls/[0-9]+([\"'[:space:]?]|$)" <<< "$seg" \
    && ! grep -qE '(-X|--method)[[:space:]=]*(GET|DELETE)' <<< "$unq"; then
    if grep -qE '(-f|-F|--field|--raw-field)[[:space:]=]+["'"'"']?body=' <<< "$seg" \
      || { grep -qE '[[:space:]]--input([[:space:]=]|$)' <<< "$unq" && input=$raw_files has_field body; }; then
      draft=false
      grep -qE '(-f|-F|--field|--raw-field)[[:space:]=]+["'"'"']?draft=true' <<< "$seg" && draft=true
      if grep -qE '[[:space:]]--input([[:space:]=]|$)' <<< "$unq"; then
        [ "$(input=$raw_files field draft)" = true ] && draft=true
      fi
      check_body "$body" "$draft"
      continue
    fi
  fi

  # A POST, explicit or implied by a field, to the pulls collection (not `pulls/<n>`).
  if grep -qE "repos/[^/[:space:]]+/[^/[:space:]]+/pulls([\"'[:space:]?]|$)" <<< "$seg" \
    && ! grep -qE '(-X|--method)[[:space:]=]*(GET|PATCH|PUT|DELETE)' <<< "$unq" \
    && grep -qE '(-X|--method)[[:space:]=]*POST|[[:space:]](-f|-F|--field|--raw-field|--input)[[:space:]=]' <<< "$unq"; then
    draft=false
    grep -qE '(-f|-F|--field|--raw-field)[[:space:]=]+["'"'"']?draft=true' <<< "$seg" && draft=true
    if grep -qE '[[:space:]]--input([[:space:]=]|$)' <<< "$unq"; then
      [ "$(input=$raw_files field draft)" = true ] && draft=true
    fi
    check_body "$body" "$draft"
  fi
done < <(split_segments "$cmd")
exit 0
