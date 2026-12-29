#!/usr/bin/env bash
# No two ADRs share a number: code and documents cite a record by its number alone, and two pull
# requests can each take "the next free one" and both be green.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
numbers=$(git ls-files 'docs/adr/ADR-*.md' | sed -n 's|^docs/adr/ADR-\([0-9]\{4\}\).*|\1|p')
[ -n "$numbers" ] || { echo "::error::docs/adr holds no record"; exit 1; }
if dups=$(sort <<< "$numbers" | uniq -d | grep .); then
  echo "::error::ADR numbers used more than once: $(tr '\n' ' ' <<< "$dups")"
  git ls-files 'docs/adr/ADR-*.md' | grep -F -f <(sed 's/^/ADR-/; s/$/-/' <<< "$dups")
  exit 1
fi
