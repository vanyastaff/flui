#!/usr/bin/env bash
# The prose stop-list of AGENTS.md ("Code for the next reader"): the words and marks that make a
# document, a changelog line or a comment read as generated filler. It reads only the lines a
# change adds, so text already on `main` is left as it is until someone edits that line.
#
# A line is checked when it is added to a Markdown file or is a `//` comment added to a Rust file.
# It fails on the long dash (U+2014) and on each phrase in `phrases` below, matched without case.
# A range is written with the en dash (U+2013) or "to"; an aside is its own sentence or a pair of
# commas. A phrase found here that is right where it stands is rephrased: the list holds only
# words that name no property a reader can check.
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
added=$(git diff --unified=0 --no-color --no-ext-diff "$base" HEAD -- '*.md' '*.rs' | awk '
  /^\+\+\+ / { path = substr($0, 7); next }
  /^@@ / { split($3, a, ","); line = substr(a[1], 2) + 0; next }
  /^\+/ {
    text = substr($0, 2)
    if (path ~ /\.md$/ || text ~ /^[[:space:]]*\/\//) print path "\t" line "\t" text
    line++
  }')

[ -n "$added" ] || exit 0
failed=0
while IFS=$'\t' read -r path line text; do
  if [[ "$text" == *$'\xe2\x80\x94'* ]]; then
    echo "::error file=$path,line=$line::a long dash (U+2014): write a range with an en dash or \"to\", an aside as its own sentence or between commas"
    failed=1
  fi
  if hit=$(grep -oiwE "$word_re" <<< "$text" | head -1); then
    echo "::error file=$path,line=$line::\"$hit\" is on the prose stop-list (tools/prose-check.sh): say what the thing does or drop the word"
    failed=1
  fi
done <<< "$added"
exit "$failed"
