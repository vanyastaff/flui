#!/usr/bin/env bash
# What a green pull request can still break on main, asked of the crates it changes and of the main
# it is about to join (docs/testing.md, "Before the merge"):
#
#   - main moved after the pull request's CI began, and the two together do not build or break a
#     check one of them brought;
#   - code the pull request's Linux lane does not build: without the features the dev-dependencies
#     turn on, for the web, and for flui-native's other hosts.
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
  git -c core.quotePath=false diff --name-only "$base" "$head" -- '*.rs' '*.toml' '*.wgsl' |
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
stubs=()
trap 'git merge --abort 2>/dev/null || true; git checkout -q "$back"; rm -f ${stubs[@]+"${stubs[@]}"}' EXIT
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

# The targets of the named packages an application builds, set in `built`: cargo refuses `--lib`
# where none of them has a library, as for `flui-cli` alone.
built=()
targets_of() { # <package…>
  built=(--bins)
  if cargo metadata --locked --no-deps --format-version 1 |
    jq -e --args '[.packages[] | select(.name | IN($ARGS.positional[])) | .targets[].kind[]]
      | any(IN("lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"))' "$@" >/dev/null; then
    built=(--lib --bins)
  fi
}

check 'no two ADRs share a number' tools/adr-numbers.sh
check 'the breaks the tests quote still find their code' \
  "${cargo[@]}" test -q --locked -p red-checks --test every_break
if [ ${#packages[@]} -gt 0 ]; then
  named=()
  for package in "${packages[@]}"; do named+=(-p "$package"); done
  check 'every target builds' "${cargo[@]}" check -q --locked --all-targets "${named[@]}"
  targets_of "${packages[@]}"
  check 'as an application builds them' \
    "${cargo[@]}" clippy -q --locked "${built[@]}" "${named[@]}" -- -D warnings

  # The packages the full lane builds for the web, less those that say `wasm = false`.
  web=()
  while IFS= read -r package; do web+=("$package"); done < <(
    cargo metadata --locked --no-deps --format-version 1 |
      jq -r '.packages[] | select(.metadata.flui.wasm != false) | .name' | grep -xF -f <(printf '%s\n' "${packages[@]}"))
  if [ ${#web[@]} -gt 0 ]; then
    rustup target add wasm32-unknown-unknown 2>/dev/null
    targets_of "${web[@]}"
    named=()
    for package in "${web[@]}"; do named+=(-p "$package"); done
    check 'for the web' \
      "${cargo[@]}" clippy -q --locked "${built[@]}" --target wasm32-unknown-unknown "${named[@]}" -- -D warnings
  fi

  if printf '%s\n' "${packages[@]}" | grep -qx flui-native; then
    check 'flui-native with no feature' \
      "${cargo[@]}" clippy -q --locked --lib -p flui-native --no-default-features -- -D warnings

    # The C compiler and the archiver of a host this machine cannot build for, for the assembly a
    # test dependency compiles: clippy links nothing, so an empty file does.
    stub=$(mktemp)
    stubs+=("$stub")
    cat > "$stub" <<'STUB'
#!/bin/sh
before=
for argument in "$@"; do
  case "$argument" in
    -out:*|/OUT:*) printf '!<arch>\n' > "${argument#?????}" ;;
    *) if [ "$before" = -o ]; then : > "$argument"; fi ;;
  esac
  before=$argument
done
STUB
    chmod +x "$stub"
    # Windows with its tests, which hold what every host but Linux leaves out; the other two as an
    # application builds them. iOS stays the full lane's: a dependency needs Xcode's SDK.
    for host in x86_64-pc-windows-msvc:--all-targets aarch64-apple-darwin:--lib aarch64-linux-android:--lib; do
      target=${host%%:*} name=${host%%:*}
      name=${name//-/_}
      rustup target add "$target" 2>/dev/null
      # A false positive in std's own macro there: rust-lang/rust-clippy#13422.
      check "flui-native for $target" \
        env "CC_$name=$stub" "CXX_$name=$stub" "AR_$name=$stub" \
        "${cargo[@]}" clippy -q --locked "${host#*:}" -p flui-native --target "$target" -- \
        -D warnings -A clippy::missing_const_for_thread_local
    done
  fi
fi

if [ ${#failed[@]} -gt 0 ]; then
  echo "merge-check: failed:" >&2
  printf '  - %s\n' "${failed[@]}" >&2
  exit 1
fi
echo "merge-check: passed in $SECONDS s"
