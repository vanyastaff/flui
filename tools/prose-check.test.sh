#!/usr/bin/env bash
# The cases of tools/prose-check.sh, run by CI's `checks` job: added prose lines (long dashes,
# stop-list words, code-span and URL exemptions) and added or renamed-into file paths (process
# markers rejected outside docs/plans/, domain words without process numbers accepted).
set -uo pipefail

check="$(cd "$(dirname "$0")" && pwd)/prose-check.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failed=0

git -C "$tmp" init -q
git -C "$tmp" config user.email test@example.com
git -C "$tmp" config user.name test
printf '# Root\n' > "$tmp/README.md"
git -C "$tmp" add README.md
git -C "$tmp" commit -q -m "base"
base=$(git -C "$tmp" rev-parse HEAD)

# check_commit <expected exit> <case name> <relative path> <content>
check_commit() {
  local want=$1 name=$2 rel=$3 body=$4 got
  git -C "$tmp" checkout -q "$base"
  git -C "$tmp" clean -fdq
  mkdir -p "$tmp/$(dirname "$rel")"
  printf '%b' "$body" > "$tmp/$rel"
  git -C "$tmp" add "$rel"
  git -C "$tmp" commit -q -m "$name"
  (cd "$tmp" && "$check" "$base" >/dev/null 2>&1)
  got=$?
  if [ "$got" != "$want" ]; then
    echo "::error file=tools/prose-check.sh::$name: exit $got, expected $want"
    failed=1
  else
    echo "ok: $name"
  fi
}

em=$'\xe2\x80\x94'

check_commit 0 'clean markdown and domain filename' 'changelog.d/2d-pipeline-primitives.md' '### Added\n\n- Cubic bicubic resampling.\n'
check_commit 0 'domain words without process numbers' 'crates/x/src/scroll_phase.rs' 'pub fn shader_stage() {}\n'
check_commit 0 'archival docs/plans exemption' 'docs/plans/specs/render/phase1_tasks.md' "Task list.\n"
check_commit 0 'long dash and stop-word inside code span or URL' 'docs/note.md' "Use \`a ${em} robust\` and https://example.com/seamless-path.\n"
check_commit 1 'long dash in markdown prose' 'docs/note.md' "One side ${em} the other.\n"
check_commit 1 'stop-list word in rust comment' 'crates/x/src/lib.rs' '// A comprehensive check.\npub fn f() {}\n'
check_commit 1 'stageN in changelog filename' 'changelog.d/stage1-2d-pipeline.md' '### Added\n\n- Entry.\n'
check_commit 1 'stepN in changelog filename' 'changelog.d/parley-step6-drop.md' '### Changed\n\n- Entry.\n'
check_commit 1 'phase_b in test filename' 'crates/x/tests/phase_b_readback.rs' 'pub fn t() {}\n'
check_commit 1 'p0 token in filename' 'changelog.d/engine-p0.md' '### Fixed\n\n- Entry.\n'
check_commit 1 'prNNN token in test filename' 'crates/x/tests/pr3498_regression.rs' 'pub fn t() {}\n'

exit "$failed"
