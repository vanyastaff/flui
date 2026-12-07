#!/usr/bin/env bash
# The prose stop-list of AGENTS.md ("Code for the next reader"): the words and marks that make a
# document, a changelog line or a comment read as generated filler. It reads only the lines a
# change adds, so text already on `main` is left as it is until someone edits that line.
#
# A line is checked when it is added to a Markdown file or is a whole-line `//` comment added to a
# Rust file; a trailing comment and a `/* */` block are not read. Code spans and URLs on the line
# are skipped, and so is nothing else: a hunk does not show where a fenced block opens.
# It fails on the long dash (U+2014) and on each phrase in `phrases` below, matched without case.
# A range is written with the en dash (U+2013) or "to"; an aside is its own sentence or a pair of
# commas. A phrase found here that is right where it stands is rephrased: the list holds only
# words that name no property a reader can check.
#
# It also checks newly added or renamed-into file paths outside `docs/plans/` against process
# markers (`stage1`, `phase_b`, `cycle2`, `wave1`, `slice3`, `step6`, `pr123`, `p0`..`p3`), so a
# branch slug carrying a step label does not leak into `changelog.d/` or `tests/` file names.
#
#   tools/prose-check.sh              the change against its merge base with origin/main
#   tools/prose-check.sh <commit>     the change from <commit> to HEAD (CI passes the merge
#                                     commit's first parent)
set -euo pipefail

phrases=(
  'seamless' 'seamlessly' 'delve' 'delves' 'comprehensive' 'robust' 'robustly' 'crucial'
  'leverage' 'leverages' 'leveraged' 'leveraging' 'essentially' 'worth noting'
  'in summary' 'in conclusion' 'needless to say'
)

root=$(git rev-parse --show-toplevel)
cd "$root"
if [ $# -gt 0 ]; then
  base=$1
else
  git fetch -q origin main || echo "prose-check: git fetch origin main failed; using the local origin/main" >&2
  base=$(git merge-base origin/main HEAD)
fi

word_re=$(IFS='|'; printf '%s' "${phrases[*]}")
# The added lines, as "path<TAB>line<TAB>text", of Markdown files and Rust comments.
added=$(git -c core.quotepath=off diff --unified=0 --no-color --no-ext-diff --no-prefix "$base" HEAD -- '*.md' '*.rs' | awk '
  # A file header is the lines between `diff --git` and the first hunk, so an added line that
  # itself starts with "++ " is never read as one.
  /^diff --git / { header = 1; path = ""; next }
  header && /^\+\+\+ / {
    path = substr($0, 5)
    sub(/\t$/, "", path)
    if (path ~ /^".*"$/) path = substr(path, 2, length(path) - 2)
    next
  }
  /^@@ / { header = 0; split($3, a, ","); line = substr(a[1], 2) + 0; next }
  header { next }
  /^\+/ {
    text = substr($0, 2)
    if (path ~ /\.md$/ || text ~ /^[[:space:]]*\/\//) print path "\t" line "\t" text
    line++
  }')

failed=0
marker_re='(^|[-_/])(stage[-_]?[0-9]+|phase[-_]?([0-9]+|[a-d])|cycle[-_]?[0-9]+|wave[-_]?[0-9]+|slice[-_]?[0-9]+|step[-_]?[0-9]+|pr[-_]?[0-9]+|p[0-3])([-_./]|$)'
while IFS= read -r path; do
  [ -n "$path" ] || continue
  [[ "$path" == docs/plans/* ]] && continue
  marker=$(grep -oiE "$marker_re" <<< "$path" | head -1 | sed -E 's/^[-_/]+//; s/[-_./]+$//' || true)
  if [ -n "$marker" ]; then
    echo "::error file=$path::\"$marker\" in file path is a process marker (AGENTS.md \"Working here\"): name the domain topic instead"
    failed=1
  fi
done < <(git -c core.quotepath=off diff --name-only --diff-filter=AR "$base" HEAD)

if [ -n "$added" ]; then
  while IFS=$'\t' read -r path line text; do
    # Code spans and links name things; only the prose around them is read.
    prose=$(sed -E 's/`[^`]*`//g; s#[a-z]+://[^[:space:])>]*##g' <<< "$text")
    if [[ "$prose" == *$'\xe2\x80\x94'* ]]; then
      echo "::error file=$path,line=$line::a long dash (U+2014): write a range with an en dash or \"to\", an aside as its own sentence or between commas"
      failed=1
    fi
    hit=$(grep -oiwE "$word_re" <<< "$prose" || true)
    if [ -n "$hit" ]; then
      echo "::error file=$path,line=$line::\"${hit%%$'\n'*}\" is on the prose stop-list (tools/prose-check.sh): say what the thing does or drop the word"
      failed=1
    fi
  done <<< "$added"
fi
exit "$failed"
