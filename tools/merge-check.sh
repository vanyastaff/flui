#!/usr/bin/env bash
# What a green pull request can still break on main, asked of the crates it changes and of the main
# it is about to join (docs/testing.md, "Before the merge"):
#
#   - main moved after the pull request's CI began, and the two together do not build or break a
#     check one of them brought;
#   - code the pull request's Linux lane does not build: without the features the dev-dependencies
#     turn on, for the web, for flui-native's other hosts, and the doctests.
#
# It merges main into a detached HEAD, runs every check there, names the ones that failed and goes
# back to the branch, which it never moves. A pull request pays no runner for it.
#
#   tools/merge-check.sh                 HEAD merged with origin/main, fetched first
#   tools/merge-check.sh --main <ref>    another main, to replay an earlier merge
set -euo pipefail

main=''
while [ $# -gt 0 ]; do
  case "$1" in
    --main) main="${2:?--main needs a commit}"; shift 2 ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "merge-check: unknown argument $1" >&2; exit 2 ;;
  esac
done

cd "$(git rev-parse --show-toplevel)"
if [ -n "$(git status --porcelain)" ]; then
  echo "merge-check: the working tree has uncommitted or untracked changes; commit them first" >&2
  exit 2
fi
if [ -z "$main" ]; then
  git fetch -q origin main
  main=origin/main
fi
main=$(git rev-parse --verify "$main^{commit}")
head=$(git rev-parse HEAD)
base=$(git merge-base "$head" "$main")

# The packages whose files the change touches: the nearest manifest above each file, the root
# package's own sources included.
packages=()
while IFS= read -r package; do packages+=("$package"); done < <(
  git -c core.quotePath=false diff --name-only --diff-filter=d "$base" "$head" -- '*.rs' '*.toml' '*.wgsl' |
    while IFS= read -r path; do
      dir=$path
      while [[ "$dir" == */* ]]; do
        dir=${dir%/*}
        [ -f "$dir/Cargo.toml" ] && break
      done
      case "$path" in
        src/*|tests/*|Cargo.toml) dir=. ;;
      esac
      [ -f "$dir/Cargo.toml" ] && printf '%s\n' "$PWD/${dir#.}"
    done | sort -u | sed 's|/$||' |
    jq -Rr --slurpfile m <(cargo metadata --locked --no-deps --format-version 1) '
      . as $dir | $m[0].packages[] | select(.manifest_path == $dir + "/Cargo.toml") | .name')

back=$(git symbolic-ref -q --short HEAD || echo "$head")
trap 'git merge --abort 2>/dev/null || true; git checkout -q "$back"' EXIT
git checkout -q --detach
if ! git merge -q --no-edit "$main"; then
  echo "merge-check: main conflicts with the change; merge it into the branch" >&2
  exit 1
fi
echo "merge-check: ${head:0:12} with main at ${main:0:12}, $(git rev-list --count "$base..$main") commits past their base; packages: ${packages[*]:-none}"

cargo=(cargo)
if cargo heli --version >/dev/null 2>&1; then cargo=(cargo heli); fi
failed=()
check() { # <what it asks> <command…>
  local what=$1 began=$SECONDS
  shift
  echo "== $what"
  "$@" || failed+=("$what")
  echo "   $((SECONDS - began)) s"
}

check 'no two ADRs share a number' tools/adr-numbers.sh
check 'the breaks the tests quote still find their code' \
  "${cargo[@]}" test -q --locked -p red-checks --test every_break
if [ ${#packages[@]} -gt 0 ]; then
  named=()
  for package in "${packages[@]}"; do named+=(-p "$package"); done
  check 'every target builds' "${cargo[@]}" check -q --locked --all-targets "${named[@]}"
  check 'as an application builds them' \
    "${cargo[@]}" clippy -q --locked --lib --bins "${named[@]}" -- -D warnings

  # The packages the full lane builds for the web, less those that say `wasm = false`.
  web=()
  while IFS= read -r package; do web+=(-p "$package"); done < <(
    cargo metadata --locked --no-deps --format-version 1 |
      jq -r '.packages[] | select(.metadata.flui.wasm != false) | .name' | grep -xF -f <(printf '%s\n' "${packages[@]}"))
  if [ ${#web[@]} -gt 0 ]; then
    rustup target add wasm32-unknown-unknown 2>/dev/null
    check 'for the web' \
      "${cargo[@]}" clippy -q --locked --lib --bins --target wasm32-unknown-unknown "${web[@]}" -- -D warnings
  fi

  if printf '%s\n' "${packages[@]}" | grep -qx flui-native; then
    check 'flui-native with no feature' \
      "${cargo[@]}" clippy -q --locked --lib -p flui-native --no-default-features -- -D warnings
    # iOS is left out: a dependency compiles Objective-C, which needs Xcode.
    for target in x86_64-pc-windows-msvc aarch64-apple-darwin aarch64-linux-android; do
      rustup target add "$target" 2>/dev/null
      check "flui-native for $target" \
        "${cargo[@]}" clippy -q --locked --lib -p flui-native --target "$target" -- -D warnings
    done
  fi

  documented=()
  while IFS= read -r package; do documented+=(-p "$package"); done < <(
    cargo metadata --locked --no-deps --format-version 1 |
      jq -r '.packages[] | select(any(.targets[]; .doctest)) | .name' | grep -xF -f <(printf '%s\n' "${packages[@]}"))
  if [ ${#documented[@]} -gt 0 ]; then
    check 'the doctests' "${cargo[@]}" test -q --locked --doc "${documented[@]}"
  fi
fi

if [ ${#failed[@]} -gt 0 ]; then
  echo "merge-check: failed:" >&2
  printf '  - %s\n' "${failed[@]}" >&2
  exit 1
fi
echo "merge-check: passed in $SECONDS s"
