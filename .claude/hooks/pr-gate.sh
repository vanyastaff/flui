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
#     one of `To follow.`, `No independent read: <reason>` and `Independent read unavailable: <reason>`
#     (docs/agents/review.md, "What `## Review` says").
#     A draft passes when `draft` is set on the call.
#
# Exit 2 refuses the call and its stderr goes back to the agent as the reason; exit 0 lets it run.
# The hook reads the call from stdin as Claude Code sends it (`tool_name`, `tool_input`), with jq
# where it is installed and with a linear awk JSON scanner where it is not (Git Bash on Windows).
# A push or a `gh` call hidden inside `bash -c '…'` is not seen.
set -uo pipefail

input=$(cat)

# Extract string/boolean JSON field $2 (top-level or inside tool_input), stripping CR.
# Mode "has" exits 0 when key $2 is present as a JSON object key and non-null, 1 otherwise;
# mode "get" prints its string or boolean value. The awk fallback is a single-pass, monotonic
# JSON token scanner (`i` increases on every loop iteration), so it never matches escaped
# `\"key\":` inside string values and cannot loop infinitely on unexpected value types.
json_query() {
  local mode=$1 key=$2
  if [ "${PR_GATE_NO_JQ:-0}" != 1 ] && command -v jq >/dev/null 2>&1; then
    if [ "$mode" = has ]; then
      jq -e --arg k "$key" '(.[$k] // .tool_input[$k]) != null' >/dev/null 2>&1 <<< "$input"
      return $?
    fi
    jq -r --arg k "$key" '.[$k] // .tool_input[$k] // empty | tostring' <<< "$input" | tr -d '\r'
  else
    awk -v mode="$mode" -v target="$key" '
      BEGIN { RS = "\x01"; found = 0; val = "" }
      {
        s = $0; n = length(s); i = 1; expect_key = 0
        while (i <= n) {
          c = substr(s, i, 1)
          if (c == "{" || c == ",") {
            expect_key = 1; i++
          } else if (c ~ /[[:space:]]/) {
            i++
          } else if (c == "\"") {
            # Parse JSON string literal starting at i.
            str = ""; i++
            while (i <= n) {
              ch = substr(s, i, 1)
              if (ch == "\\") {
                nx = (i < n) ? substr(s, i + 1, 1) : ""
                if (nx == "n") str = str "\n"
                else if (nx == "t") str = str "\t"
                else if (nx == "r") { }
                else str = str nx
                i += 2
              } else if (ch == "\"") {
                i++; break
              } else {
                if (ch != "\r") str = str ch
                i++
              }
            }
            if (expect_key) {
              while (i <= n && substr(s, i, 1) ~ /[[:space:]]/) i++
              if (i <= n && substr(s, i, 1) == ":") {
                i++; expect_key = 0
                if (str == target) {
                  while (i <= n && substr(s, i, 1) ~ /[[:space:]]/) i++
                  vc = (i <= n) ? substr(s, i, 1) : ""
                  if (vc == "\"") {
                    v = ""; i++
                    while (i <= n) {
                      ch = substr(s, i, 1)
                      if (ch == "\\") {
                        nx = (i < n) ? substr(s, i + 1, 1) : ""
                        if (nx == "n") v = v "\n"
                        else if (nx == "t") v = v "\t"
                        else if (nx == "r") { }
                        else v = v nx
                        i += 2
                      } else if (ch == "\"") {
                        i++; break
                      } else {
                        if (ch != "\r") v = v ch
                        i++
                      }
                    }
                    found = 1; val = v; break
                  } else if (substr(s, i, 4) == "true" && substr(s, i + 4, 1) !~ /[[:alnum:]_]/) {
                    found = 1; val = "true"; break
                  } else if (substr(s, i, 5) == "false" && substr(s, i + 5, 1) !~ /[[:alnum:]_]/) {
                    found = 1; val = "false"; break
                  } else if (substr(s, i, 4) == "null" && substr(s, i + 4, 1) !~ /[[:alnum:]_]/) {
                    i += 4
                  }
                }
              } else {
                expect_key = 0
              }
            }
          } else {
            expect_key = 0; i++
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
  local text=${1//$'\r'/} missing=() names review_sec has_pre has_rev
  if [[ "$text" == *$'\n'* ]]; then
    # Multi-line body: match real H2 headings at column 0 outside CommonMark fenced code blocks
    # (opening fence of N >= 3 backticks/tildes closes only on a bare fence of >= N same chars).
    # No pattern here uses `{n,m}`: mawk 1.3.4, the awk of Ubuntu 24.04, aborts on it, and the hook
    # then refuses every body.
    read -r has_pre has_rev < <(awk '
      BEGIN { pre = 0; rev = 0; fch = ""; flen = 0 }
      /^ ? ? ?(````*|~~~~*)/ {
        line = $0; sub(/^ ? ? ?/, "", line)
        ch = substr(line, 1, 1)
        match(line, /^(`+|~+)/); n = RLENGTH
        rest = substr(line, n + 1)
        if (fch == "") {
          if (ch == "~" || index(rest, "`") == 0) { fch = ch; flen = n; next }
        } else if (ch == fch && n >= flen && rest ~ /^[[:space:]]*$/) {
          fch = ""; flen = 0; next
        }
      }
      fch != "" { next }
      /^## Preflight([[:space:]]|$)/ { pre = 1 }
      /^## Review([[:space:]]|$)/ { rev = 1 }
      END { printf "%d %d\n", pre, rev }
    ' <<< "$text")
    [ "$has_pre" = 1 ] || missing+=('## Preflight')
    [ "$has_rev" = 1 ] || missing+=('## Review')
  else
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
      BEGIN { in_rev = 0; fch = ""; flen = 0 }
      /^ ? ? ?(````*|~~~~*)/ {
        line = $0; sub(/^ ? ? ?/, "", line)
        ch = substr(line, 1, 1)
        match(line, /^(`+|~+)/); n = RLENGTH
        rest = substr(line, n + 1)
        if (fch == "") {
          if (ch == "~" || index(rest, "`") == 0) { fch = ch; flen = n; if (in_rev) print; next }
        } else if (ch == fch && n >= flen && rest ~ /^[[:space:]]*$/) {
          fch = ""; flen = 0; if (in_rev) print; next
        }
      }
      fch == "" && /^## Review([[:space:]]|$)/ { in_rev = 1; next }
      fch == "" && in_rev && /^## [^#]/ { exit }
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

  if grep -qiE '(read \((change|design)\)|reviewed) at `?[0-9a-f]{7,40}`?|independent read unavailable:|no independent read:[[:space:]]*[^[:space:]<]' <<< "$review_sec"; then
    return 0
  fi
  if grep -qiE '^[[:space:]]*((review )?to follow)\.?[[:space:]]*$' <<< "$review_sec"; then
    return 0
  fi
  refuse "the ## Review section names no reviewed commit (write \"Read (change) at <sha>\" / \"Reviewed at \`<sha>\`\" from AGENTS.md \"Before a merge\", \"No independent read: <reason>\" where that section asks for none, \"To follow.\" on its own line while the read runs, or \"Independent read unavailable: <reason>\"), or open it as a draft."
}

# A path as the shell would read it: outer quotes taken off, a leading ~ expanded.
unquote() {
  local p=$1
  p=${p#\"}; p=${p%\"}; p=${p#\'}; p=${p%\'}
  [[ "$p" == "~"* ]] && p="$HOME${p#\~}"
  printf '%s' "$p"
}

resolve_path() {
  local p
  p=$(unquote "$1")
  if is_abs "$p"; then printf '%s' "$p"; else printf '%s' "$dir/$p"; fi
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

# Split $cmd into RS-delimited shell segments on unquoted `&&`, `||`, `;`, `|`, and newlines,
# keeping `'...'`, `$'...'`, `"..."` (including nested `$(...)` command substitutions) and
# `<<[-]?TAG ... TAG` heredocs together inside one segment.
split_segments() {
  awk '
    BEGIN { RS = "\x01"; sq = 0; csq = 0; dq = 0; cmdsub = 0; htag = ""; htab = 0; buf = "" }
    {
      s = $0; n = length(s); i = 1
      while (i <= n) {
        if (htag != "") {
          # Inside heredoc body: read line by line until TAG matches.
          nl = index(substr(s, i), "\n")
          if (nl == 0) { line = substr(s, i); i = n + 1 }
          else { line = substr(s, i, nl - 1); i += nl }
          chk = line
          if (htab) sub(/^\t+/, "", chk)
          buf = buf line (nl > 0 ? "\n" : "")
          if (chk == htag) { htag = ""; htab = 0 }
          continue
        }
        c = substr(s, i, 1)
        nx = (i < n) ? substr(s, i + 1, 1) : ""
        if (sq) {
          buf = buf c
          if (c == "'"'"'") sq = 0
          i++
        } else if (csq) {
          if (c == "\\" && nx != "") { buf = buf c nx; i += 2 }
          else { buf = buf c; if (c == "'"'"'") csq = 0; i++ }
        } else if (dq && cmdsub == 0) {
          if (c == "$" && nx == "(") {
            cmdsub = 1; buf = buf "$("; i += 2
          } else if (c == "\\" && nx == "\n") {
            i += 2
          } else if (c == "\\" && nx != "") {
            buf = buf c nx; i += 2
          } else {
            buf = buf c
            if (c == "\"") dq = 0
            i++
          }
        } else {
          # Either top-level unquoted or inside $(...) where inner quotes/heredocs appear.
          if (cmdsub > 0) {
            if (c == "(") { cmdsub++; buf = buf c; i++; continue }
            if (c == ")") { cmdsub--; buf = buf c; i++; continue }
          }
          # Heredoc start `<<` (not `<<<`).
          if (c == "<" && nx == "<" && substr(s, i + 2, 1) != "<") {
            rest = substr(s, i + 2)
            hdash = 0
            if (substr(rest, 1, 1) == "-") { hdash = 1; rest = substr(rest, 2) }
            sub(/^[[:space:]]+/, "", rest)
            if (match(rest, /^("[^"]+"|'"'"'[^'"'"']+'"'"'|[A-Za-z_][A-Za-z0-9_]*)/)) {
              rawt = substr(rest, RSTART, RLENGTH)
              gsub(/^["'"'"']|["'"'"']$/, "", rawt)
              nl = index(substr(s, i), "\n")
              if (nl > 0) {
                buf = buf substr(s, i, nl)
                i += nl
                htag = rawt; htab = hdash
                continue
              }
            }
          }
          if (c == "$" && nx == "'"'"'") {
            csq = 1; buf = buf "$'"'"'"; i += 2
          } else if (c == "$" && nx == "(") {
            cmdsub++; buf = buf "$("; i += 2
          } else if (c == "'"'"'") {
            sq = 1; buf = buf c; i++
          } else if (c == "\"") {
            if (cmdsub == 0) { dq = 1; buf = buf c; i++ }
            else {
              # Inside $(...): consume inner double-quoted literal without ending outer dq.
              buf = buf c; i++
              while (i <= n) {
                ic = substr(s, i, 1); inx = (i < n) ? substr(s, i + 1, 1) : ""
                if (ic == "\\" && inx != "") { buf = buf ic inx; i += 2 }
                else { buf = buf ic; i++; if (ic == "\"") break }
              }
            }
          } else if (c == "\\" && nx == "\n") {
            buf = buf " "; i += 2
          } else if (c == "\\" && nx != "") {
            buf = buf c nx; i += 2
          } else if (cmdsub == 0 && ((c == "&" && nx == "&") || (c == "|" && nx == "|"))) {
            printf "%s\x1e", buf; buf = ""; i += 2
          } else if (cmdsub == 0 && (c == ";" || c == "|" || c == "\n")) {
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

# Replace quoted literals (and heredoc bodies) with `Q` so option detection never matches text inside `--title "..."`.
strip_quoted() {
  awk '
    BEGIN { RS = "\x01"; sq = 0; csq = 0; dq = 0; cmdsub = 0; htag = ""; htab = 0 }
    {
      s = $0; n = length(s); i = 1
      while (i <= n) {
        if (htag != "") {
          nl = index(substr(s, i), "\n")
          if (nl == 0) { line = substr(s, i); i = n + 1 }
          else { line = substr(s, i, nl - 1); i += nl }
          chk = line; if (htab) sub(/^\t+/, "", chk)
          if (chk == htag) { htag = ""; htab = 0; printf "Q" }
          continue
        }
        c = substr(s, i, 1); nx = (i < n) ? substr(s, i + 1, 1) : ""
        if (sq) { if (c == "'"'"'") { sq = 0; printf "Q" }; i++ }
        else if (csq) { if (c == "\\" && nx != "") i += 2; else { if (c == "'"'"'") { csq = 0; printf "Q" }; i++ } }
        else if (dq && cmdsub == 0) {
          if (c == "$" && nx == "(") { cmdsub = 1; i += 2 }
          else if (c == "\\" && nx != "") i += 2
          else { if (c == "\"") { dq = 0; printf "Q" }; i++ }
        } else if (cmdsub > 0) {
          if (c == "(") cmdsub++
          else if (c == ")") { cmdsub--; if (cmdsub == 0 && !dq) printf "Q" }
          i++
        } else if (c == "<" && nx == "<" && substr(s, i + 2, 1) != "<") {
          rest = substr(s, i + 2); hdash = 0
          if (substr(rest, 1, 1) == "-") { hdash = 1; rest = substr(rest, 2) }
          sub(/^[[:space:]]+/, "", rest)
          if (match(rest, /^("[^"]+"|'"'"'[^'"'"']+'"'"'|[A-Za-z_][A-Za-z0-9_]*)/)) {
            rawt = substr(rest, RSTART, RLENGTH); gsub(/^["'"'"']|["'"'"']$/, "", rawt)
            nl = index(substr(s, i), "\n")
            if (nl > 0) { printf "<<"; i += nl; htag = rawt; htab = hdash; continue }
          }
          printf "%s", c; i++
        } else if (c == "$" && nx == "'"'"'") { csq = 1; i += 2 }
        else if (c == "$" && nx == "(") { cmdsub = 1; i += 2 }
        else if (c == "'"'"'") { sq = 1; i++ }
        else if (c == "\"") { dq = 1; i++ }
        else { printf "%s", c; i++ }
      }
    }
  ' <<< "$1"
}

# Extract the body of the first heredoc (`<<[-]?TAG\n...\nTAG`) in $1, if any.
heredoc_body() {
  awk '
    BEGIN { RS = "\x01" }
    {
      s = $0
      if (match(s, /<<-?[[:space:]]*("[^"]+"|'"'"'[^'"'"']+'"'"'|[A-Za-z_][A-Za-z0-9_]*)[^\n]*\n/)) {
        hdr = substr(s, RSTART, RLENGTH)
        hdash = (substr(hdr, 1, 3) == "<<-")
        sub(/^<<-?[[:space:]]*/, "", hdr)
        match(hdr, /^("[^"]+"|'"'"'[^'"'"']+'"'"'|[A-Za-z_][A-Za-z0-9_]*)/)
        tag = substr(hdr, RSTART, RLENGTH)
        gsub(/^["'"'"']|["'"'"']$/, "", tag)
        rest = substr(s, RSTART + 0)
        nl = index(substr(s, match(s, /<<-?/)), "\n")
        pos = RSTART + nl
        body = substr(s, pos)
        n = split(body, lines, "\n")
        out = ""
        for (k = 1; k <= n; k++) {
          chk = lines[k]; if (hdash) sub(/^\t+/, "", chk)
          if (chk == tag) break
          out = out (k > 1 ? "\n" : "") lines[k]
        }
        printf "%s", out
      }
    }
  ' <<< "$1"
}

# Files a segment reads a body from: `-F body=@f`, `--input f`, `--body-file f`, `-F f`, `$(cat f)`,
# and stdin fed by `cat f |` or `< f` when the body is `@-` or `-`.
body_files() {
  local seg=$1 whole=$2
  grep -oE '=@("[^"]+"|'"'"'[^'"'"']+'"'"'|[^@"'"'"'[:space:]]+)' <<< "$seg" | sed 's/^=@//' | grep -v '^-$'
  grep -oE -- '(^|[[:space:]])(--input|--body-file|-F)[[:space:]=]+("[^"]+"|'"'"'[^'"'"']+'"'"'|[^[:space:]]+)' <<< "$seg" \
    | sed -E 's/^[[:space:]]*(--input|--body-file|-F)[[:space:]=]+//' | grep -vE '^["'"'"']?[A-Za-z0-9_]+=' | grep -v '^-$'
  grep -oE '\$\(cat[[:space:]]+("[^"]+"|'"'"'[^'"'"']+'"'"'|[^)<]+)\)' <<< "$seg" \
    | sed -E 's/^\$\(cat[[:space:]]+//; s/\)$//'
  if grep -qE '=@-([\"'"'"'[:space:]]|$)|(^|[[:space:]])(--input|--body-file|-F)[[:space:]=]+-([[:space:]]|$)' <<< "$seg"; then
    grep -oE '(^|[[:space:]])cat[[:space:]]+("[^"]+"|'"'"'[^'"'"']+'"'"'|[^|[:space:]]+)[[:space:]]*\|' <<< "$whole" \
      | sed -E 's/^[[:space:]]*cat[[:space:]]+//; s/[[:space:]]*\|$//'
    grep -oE '([[:space:]]|^)<[[:space:]]*("[^"]+"|'"'"'[^'"'"']+'"'"'|[^<>|[:space:]]+)' <<< "$seg" \
      | sed -E 's/^[[:space:]]*<[[:space:]]*//'
  fi
}

# Walk CLI tokens of $1 left-to-right (skipping quoted values of other flags like `--title`)
# and extract the value of `--body`, `-b`, or `-f/-F/--field/--raw-field body=...`.
inline_arg_body() {
  local seg=$1 hbody
  hbody=$(heredoc_body "$seg")
  if [ -n "$hbody" ]; then
    printf '%s' "$hbody"
    return
  fi
  awk '
    function read_tok(str, pos,    c, nx, out, start) {
      while (pos <= len && substr(str, pos, 1) ~ /[[:space:]]/) pos++
      if (pos > len) { R_END = pos; return "" }
      out = ""
      while (pos <= len && substr(str, pos, 1) !~ /[[:space:]]/) {
        c = substr(str, pos, 1); nx = (pos < len) ? substr(str, pos + 1, 1) : ""
        if (c == "'"'"'") {
          pos++
          while (pos <= len && substr(str, pos, 1) != "'"'"'") { out = out substr(str, pos, 1); pos++ }
          if (pos <= len) pos++
        } else if (c == "$" && nx == "'"'"'") {
          pos += 2
          while (pos <= len) {
            ch = substr(str, pos, 1)
            if (ch == "\\" && pos < len) {
              esc = substr(str, pos + 1, 1)
              if (esc == "n") out = out "\n"
              else if (esc == "t") out = out "\t"
              else if (esc == "r") { }
              else out = out esc
              pos += 2
            } else if (ch == "'"'"'") { pos++; break }
            else { out = out ch; pos++ }
          }
        } else if (c == "\"") {
          pos++
          while (pos <= len) {
            ch = substr(str, pos, 1)
            if (ch == "\\" && pos < len) { out = out substr(str, pos + 1, 1); pos += 2 }
            else if (ch == "\"") { pos++; break }
            else { out = out ch; pos++ }
          }
        } else if (c == "\\" && pos < len) {
          out = out nx; pos += 2
        } else {
          out = out c; pos++
        }
      }
      R_END = pos
      return out
    }
    BEGIN { RS = "\x01" }
    {
      s = $0; len = length(s); p = 1; prev = ""
      while (p <= len) {
        t = read_tok(s, p); p = R_END
        if (prev == "--body" || prev == "-b") { printf "%s", t; exit }
        if (prev ~ /^(-f|-F|--field|--raw-field)$/ && substr(t, 1, 5) == "body=") {
          printf "%s", substr(t, 6); exit
        }
        if (substr(t, 1, 7) == "--body=") { printf "%s", substr(t, 8); exit }
        if (substr(t, 1, 3) == "-b=" ) { printf "%s", substr(t, 4); exit }
        if (t ~ /^(-f|-F|--field|--raw-field)body=/) {
          sub(/^(-f|-F|--field|--raw-field)body=/, "", t); printf "%s", t; exit
        }
        prev = t
      }
    }
  ' <<< "$seg"
}

# Check whether a `gh api` segment passes `-f/-F/--field/--raw-field <name>=<val>` (or `<name>=` prefix when $3 is empty).
has_api_field() {
  local seg=$1 fname=$2 fval=${3:-}
  awk -v fname="$fname" -v fval="$fval" '
    function read_tok(str, pos,    c, nx, out) {
      while (pos <= len && substr(str, pos, 1) ~ /[[:space:]]/) pos++
      if (pos > len) { R_END = pos; return "" }
      out = ""
      while (pos <= len && substr(str, pos, 1) !~ /[[:space:]]/) {
        c = substr(str, pos, 1); nx = (pos < len) ? substr(str, pos + 1, 1) : ""
        if (c == "'"'"'") {
          pos++; while (pos <= len && substr(str, pos, 1) != "'"'"'") { out = out substr(str, pos, 1); pos++ }
          if (pos <= len) pos++
        } else if (c == "\"") {
          pos++; while (pos <= len) {
            ch = substr(str, pos, 1)
            if (ch == "\\" && pos < len) { out = out substr(str, pos + 1, 1); pos += 2 }
            else if (ch == "\"") { pos++; break }
            else { out = out ch; pos++ }
          }
        } else if (c == "\\" && pos < len) { out = out nx; pos += 2 }
        else { out = out c; pos++ }
      }
      R_END = pos; return out
    }
    BEGIN { RS = "\x01"; hit = 0 }
    {
      s = $0; len = length(s); p = 1; prev = ""; pfx = fname "="; plen = length(pfx)
      while (p <= len) {
        t = read_tok(s, p); p = R_END
        cand = ""
        if (prev ~ /^(-f|-F|--field|--raw-field)$/) cand = t
        else if (t ~ /^(-f|-F|--field|--raw-field)=/) { cand = t; sub(/^(-f|-F|--field|--raw-field)=/, "", cand) }
        if (cand != "" && substr(cand, 1, plen) == pfx) {
          v = substr(cand, plen + 1)
          if (fval == "" || v == fval) { hit = 1; break }
        }
        prev = t
      }
    }
    END { exit (hit ? 0 : 1) }
  ' <<< "$seg"
}

# Extract `body: "..."` or `"body": "..."` from a GraphQL query / `--input` payload, unescaping `\n`, `\t`, `\"`, `\\`.
graphql_body() {
  local src=$1 mode=${2:-get}
  awk -v mode="$mode" '
    BEGIN { RS = "\x01"; found = 0; val = "" }
    {
      s = $0; n = length(s); i = 1
      while (i <= n) {
        c = substr(s, i, 1)
        # Check for unquoted GraphQL input field `body:` or JSON key `"body":` outside string values.
        if (c == "\"") {
          # Parse string; check if it is `"body"` followed by `:`.
          kstr = ""; i++
          while (i <= n) {
            ch = substr(s, i, 1)
            if (ch == "\\" && i < n) { kstr = kstr substr(s, i + 1, 1); i += 2 }
            else if (ch == "\"") { i++; break }
            else { kstr = kstr ch; i++ }
          }
          j = i; while (j <= n && substr(s, j, 1) ~ /[[:space:]]/) j++
          if (kstr == "body" && j <= n && substr(s, j, 1) == ":") {
            i = j + 1
          } else {
            continue
          }
        } else if (substr(s, i, 4) == "body" && (i == 1 || substr(s, i - 1, 1) !~ /[[:alnum:]_$]/) && substr(s, i + 4, 1) !~ /[[:alnum:]_]/) {
          j = i + 4; while (j <= n && substr(s, j, 1) ~ /[[:space:]]/) j++
          if (j <= n && substr(s, j, 1) == ":") {
            i = j + 1
          } else {
            i++; continue
          }
        } else {
          i++; continue
        }
        while (i <= n && substr(s, i, 1) ~ /[[:space:]]/) i++
        if (i <= n && substr(s, i, 1) == "\"") {
          found = 1; v = ""; i++
          while (i <= n) {
            ch = substr(s, i, 1)
            if (ch == "\\") {
              nx = (i < n) ? substr(s, i + 1, 1) : ""
              if (nx == "n") v = v "\n"
              else if (nx == "t") v = v "\t"
              else if (nx == "r") { }
              else v = v nx
              i += 2
            } else if (ch == "\"") {
              i++; break
            } else {
              if (ch != "\r") v = v ch
              i++
            }
          }
          val = v; break
        } else if (i <= n && substr(s, i, 1) == "$") {
          found = 2; break
        }
      }
    }
    END {
      if (mode == "has") exit (found > 0 ? 0 : 1)
      if (found == 1) printf "%s", val
    }
  ' <<< "$src"
}

raw_files_text() {
  local seg=$1 from_files="" got_file=0 file rpath
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    rpath=$(resolve_path "$file")
    if [ -f "$rpath" ]; then
      [ "$got_file" = 1 ] && from_files+=$'\n'
      from_files+=$(cat "$rpath")
      got_file=1
    fi
  done < <(body_files "$seg" "$cmd")
  [ "$got_file" = 1 ] && printf '%s' "$from_files"
}

body_text() {
  local seg=$1 from_files
  from_files=$(raw_files_text "$seg")
  if [ -n "$from_files" ]; then
    if [[ "$from_files" =~ ^[[:space:]]*\{ ]] && grep -qE '(^|[[:space:]])--input([[:space:]=]|$)' <<< "$(strip_quoted "$seg")"; then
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

  # `cd <dir>` moves the directory a later push or relative file read in the command runs in.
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
    grep -qE '(^|[[:space:]])(--draft|-d)([[:space:]]|$)' <<< "$unq" && draft=true
    if grep -qE '(^|[[:space:]])(--body-file|-F)[[:space:]=]+[^[:space:]]+' <<< "$unq" \
      && ! grep -qE '(^|[[:space:]])(--body-file|-F)[[:space:]=]+-([[:space:]]|$)' <<< "$unq"; then
      check_body "$(raw_files_text "$seg")" "$draft"
    else
      check_body "$(body_text "$seg")" "$draft"
    fi
    continue
  fi

  # `gh pr edit` when it replaces the body (`--body`, `-b`, `--body-file`, `-F`).
  if [[ "$unq" =~ ^gh([[:space:]]+(-[R]|--repo)([[:space:]=]+[^[:space:]]+))*[[:space:]]+pr[[:space:]]+edit([[:space:]]|$) ]]; then
    if grep -qE '(^|[[:space:]])(--body|--body-file|-b|-F)([[:space:]=]|Q|$)' <<< "$unq"; then
      if grep -qE '(^|[[:space:]])(--body-file|-F)[[:space:]=]+[^[:space:]]+' <<< "$unq" \
        && ! grep -qE '(^|[[:space:]])(--body-file|-F)[[:space:]=]+-([[:space:]]|$)' <<< "$unq"; then
        check_body "$(raw_files_text "$seg")" false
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
  if grep -qE '(^|[[:space:]])graphql([[:space:]]|$)' <<< "$unq"; then
    q_inline=$(inline_arg_body "$(sed -E 's/(^|[[:space:]])(-f|-F|--field|--raw-field)[[:space:]=]+(["'"'"']?)query=/\1\2 \3body=/' <<< "$seg")")
    gql_src="$q_inline"$'\n'"$raw_files"
    if grep -q 'createPullRequest' <<< "$gql_src"; then
      draft=false
      grep -qE '(^|[^[:alnum:]_])"?draft"?[[:space:]]*:[[:space:]]*true([^[:alnum:]_]|$)' <<< "$gql_src" && draft=true
      has_api_field "$seg" draft true && draft=true
      gbody=$(graphql_body "$raw_files")
      [ -n "$gbody" ] || gbody=$(graphql_body "$q_inline")
      [ -n "$gbody" ] || gbody=$(inline_arg_body "$seg")
      check_body "$gbody" "$draft"
      continue
    fi
    if grep -q 'updatePullRequest' <<< "$gql_src" && graphql_body "$gql_src" has; then
      gbody=$(graphql_body "$raw_files")
      [ -n "$gbody" ] || gbody=$(graphql_body "$q_inline")
      [ -n "$gbody" ] || gbody=$(inline_arg_body "$seg")
      check_body "$gbody" false
      continue
    fi
    continue
  fi

  # A PATCH/POST updating an existing pull request's body (`repos/<owner>/<repo>/pulls/<n>`).
  if grep -qE "repos/[^/[:space:]]+/[^/[:space:]]+/pulls/[0-9]+([\"'[:space:]?]|$)" <<< "$seg" \
    && ! grep -qE '(^|[[:space:]])(-X|--method)[[:space:]=]*(GET|DELETE)([[:space:]]|$)' <<< "$unq"; then
    if has_api_field "$seg" body \
      || { grep -qE '(^|[[:space:]])--input([[:space:]=]|$)' <<< "$unq" && { [ -z "$raw_files" ] || input=$raw_files has_field body; }; }; then
      draft=false
      has_api_field "$seg" draft true && draft=true
      if grep -qE '(^|[[:space:]])--input([[:space:]=]|$)' <<< "$unq" && [ -n "$raw_files" ]; then
        [ "$(input=$raw_files field draft)" = true ] && draft=true
      fi
      check_body "$body" "$draft"
      continue
    fi
  fi

  # A POST, explicit or implied by a field, to the pulls collection (not `pulls/<n>`).
  if grep -qE "repos/[^/[:space:]]+/[^/[:space:]]+/pulls([\"'[:space:]?]|$)" <<< "$seg" \
    && ! grep -qE '(^|[[:space:]])(-X|--method)[[:space:]=]*(GET|PATCH|PUT|DELETE)([[:space:]]|$)' <<< "$unq" \
    && grep -qE '(^|[[:space:]])((-X|--method)[[:space:]=]*POST|(-f|-F|--field|--raw-field|--input)[[:space:]=])' <<< "$unq"; then
    draft=false
    has_api_field "$seg" draft true && draft=true
    if grep -qE '(^|[[:space:]])--input([[:space:]=]|$)' <<< "$unq" && [ -n "$raw_files" ]; then
      [ "$(input=$raw_files field draft)" = true ] && draft=true
    fi
    check_body "$body" "$draft"
  fi
done < <(split_segments "$cmd")
exit 0
