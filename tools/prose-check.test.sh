#!/usr/bin/env bash
# The cases of tools/prose-check.sh and tools/preflight.sh's dirty-tree guard, run by CI's `checks`
# job: added prose lines (long dashes, stop-list words, code-span and URL exemptions), added,
# copied or renamed-into file paths (process markers rejected outside docs/plans/, domain words
# accepted), and preflight refusal on uncommitted working-tree changes unless `--allow-dirty`.
set -uo pipefail

tools_dir="$(cd "$(dirname "$0")" && pwd)"
check="$tools_dir/prose-check.sh"
preflight="$tools_dir/preflight.sh"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
repo="$tmp/repo"
mkdir -p "$repo/docs" || exit 1
failed=0

git -C "$repo" init -q || exit 1
git -C "$repo" config user.email test@example.com || exit 1
git -C "$repo" config user.name test || exit 1
git -C "$repo" config commit.gpgsign false || exit 1
printf '# Root\n' > "$repo/README.md"
printf 'Old notes.\n' > "$repo/docs/stage1_old.md"
git -C "$repo" add README.md docs/stage1_old.md || exit 1
git -C "$repo" commit -q -m "base" || exit 1
base=$(git -C "$repo" rev-parse HEAD) || exit 1
[ -n "$base" ] || exit 1
git -C "$repo" update-ref refs/remotes/origin/main "$base" || exit 1

# check_commit <expected exit> <case name> <relative path> <content>
check_commit() {
  local want=$1 name=$2 rel=$3 body=$4 got
  if ! git -C "$repo" checkout -q "$base" || ! git -C "$repo" clean -fdq; then
    echo "::error file=tools/prose-check.test.sh::$name: failed to reset scratch repo"
    failed=1
    return
  fi
  mkdir -p "$repo/$(dirname "$rel")"
  printf '%b' "$body" > "$repo/$rel"
  if ! git -C "$repo" add "$rel" || ! git -C "$repo" commit -q -m "$name"; then
    echo "::error file=tools/prose-check.test.sh::$name: failed to commit fixture"
    failed=1
    return
  fi
  (cd "$repo" && "$check" "$base" >/dev/null 2>&1)
  got=$?
  if [ "$got" != "$want" ]; then
    echo "::error file=tools/prose-check.sh::$name: exit $got, expected $want"
    failed=1
  else
    echo "ok: $name"
  fi
}

# check_rename <expected exit> <case name> <from> <to>
check_rename() {
  local want=$1 name=$2 src=$3 dst=$4 got
  if ! git -C "$repo" checkout -q "$base" || ! git -C "$repo" clean -fdq; then
    echo "::error file=tools/prose-check.test.sh::$name: failed to reset scratch repo"
    failed=1
    return
  fi
  mkdir -p "$repo/$(dirname "$dst")"
  if ! git -C "$repo" mv "$src" "$dst" || ! git -C "$repo" commit -q -m "$name"; then
    echo "::error file=tools/prose-check.test.sh::$name: failed to commit rename fixture"
    failed=1
    return
  fi
  (cd "$repo" && "$check" "$base" >/dev/null 2>&1)
  got=$?
  if [ "$got" != "$want" ]; then
    echo "::error file=tools/prose-check.sh::$name: exit $got, expected $want"
    failed=1
  else
    echo "ok: $name"
  fi
}

em=$'\xe2\x80\x94'

check_commit 0 'clean markdown and domain filename' 'changelog.d/2d-pipeline-primitives.md' '### Added\n\n- Bicubic resampling.\n'
check_commit 0 'domain words without process numbers' 'crates/x/src/scroll_phase.rs' 'pub fn shader_stage() {}\n'
check_commit 0 'english word phased in filename' 'crates/x/tests/phased_flush.rs' 'pub fn t() {}\n'
check_commit 0 'display-p3 color-space filename' 'changelog.d/display-p3-gamut.md' '### Added\n\n- Wide gamut.\n'
check_commit 0 'archival docs/plans exemption' 'docs/plans/specs/render/phase1_tasks.md' "Task list.\n"
check_commit 0 'long dash and stop-word inside code span or URL' 'docs/note.md' "Use \`a ${em} robust\` and https://example.com/seamless-path.\n"
check_rename 0 'rename away from historical process-marker filename' 'docs/stage1_old.md' 'docs/pipeline_notes.md'
check_commit 1 'long dash in markdown prose' 'docs/note.md' "One side ${em} the other.\n"
check_commit 1 'stop-list word in rust comment' 'crates/x/src/lib.rs' '// A comprehensive check.\npub fn f() {}\n'
check_commit 1 'stageN in changelog filename' 'changelog.d/stage1-2d-pipeline.md' '### Added\n\n- Entry.\n'
check_commit 1 'dot-delimited stageN in filename' 'changelog.d/engine.stage1.md' '### Added\n\n- Entry.\n'
check_commit 1 'stepN in changelog filename' 'changelog.d/parley-step6-drop.md' '### Changed\n\n- Entry.\n'
check_commit 1 'phase_b in test filename' 'crates/x/tests/phase_b_readback.rs' 'pub fn t() {}\n'
check_commit 1 'cycleN in filename' 'crates/x/tests/cycle2_fixes.rs' 'pub fn t() {}\n'
check_commit 1 'waveN in filename' 'changelog.d/wave1-cleanup.md' '### Fixed\n\n- Entry.\n'
check_commit 1 'sliceN in filename' 'crates/x/tests/slice3_layout.rs' 'pub fn t() {}\n'
check_commit 1 'prNNN token in test filename' 'crates/x/tests/pr3498_regression.rs' 'pub fn t() {}\n'
check_rename 1 'rename into process-marker filename' 'README.md' 'docs/phase_a_readme.md'

# Preflight dirty-tree refusal and `--allow-dirty` override.
git -C "$repo" checkout -q "$base" && git -C "$repo" clean -fdq
(cd "$repo" && "$preflight" --no-mutants >/dev/null 2>&1)
if [ "$?" != 0 ]; then
  echo "::error file=tools/preflight.sh::clean working tree: expected exit 0"
  failed=1
else
  echo "ok: preflight clean working tree"
fi

printf 'uncommitted\n' > "$repo/untracked.txt"
(cd "$repo" && "$preflight" --no-mutants >/dev/null 2>&1)
if [ "$?" != 2 ]; then
  echo "::error file=tools/preflight.sh::dirty working tree refused: expected exit 2"
  failed=1
else
  echo "ok: preflight dirty working tree refused"
fi

(cd "$repo" && "$preflight" --no-mutants --allow-dirty >/dev/null 2>&1)
if [ "$?" != 0 ]; then
  echo "::error file=tools/preflight.sh::dirty working tree with --allow-dirty: expected exit 0"
  failed=1
else
  echo "ok: preflight --allow-dirty override"
fi

exit "$failed"
