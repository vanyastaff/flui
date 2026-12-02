#!/usr/bin/env bash
# Installs the tools this repository's checks run, at the versions they are pinned to, on a
# Linux host that lacks them: a Claude Code cloud session (through .claude/hooks/session-start.sh)
# or a new machine. A tool already installed at its version is skipped, so a second run takes a
# second and changes nothing.
#
# Versions CI pins are read from the workflow that pins them; cargo-heli and cargo-gamma, which no
# CI job runs, are pinned here. Cloud sessions reach crates.io and the Go module proxy but not
# GitHub release downloads, so every tool is built from source: the first run takes several
# minutes, and the cloud environment caches the container once the session-start hook ends.
#
#   tools/cloud-setup.sh           install what is missing
#   tools/cloud-setup.sh --check   list what is missing and exit 1 if anything is
set -euo pipefail

check=0
case "${1:-}" in
  '') ;;
  --check) check=1 ;;
  -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
  *) echo "cloud-setup: unknown argument $1" >&2; exit 2 ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

# Not in any workflow.
CARGO_HELI_VERSION=0.0.7
CARGO_GAMMA_VERSION=0.8.0

# The version a workflow pins for `<crate>@<version>` in an install-action `tool:` list.
pinned_tool() {
  grep -hoE "(^|[ ,:])$1@[0-9][0-9.]*" .github/workflows/*.yml | head -n 1 | sed 's/.*@//'
}
# The value of `<NAME>: <version>` in ci.yml's env.
pinned_env() {
  sed -n "s/^[[:space:]]*$1:[[:space:]]*\([0-9][0-9.]*\)[[:space:]]*$/\1/p" .github/workflows/ci.yml | head -n 1
}

missing=0
note() { echo "cloud-setup: $*" >&2; }

# The pinned toolchain and its components; rustup installs it on the first cargo call too, but a
# component listed in rust-toolchain.toml is only fetched here.
if ! command -v rustup >/dev/null; then
  note "rustup is not installed; install it from https://rustup.rs first"
  exit 1
fi
if [ "$check" = 1 ]; then
  rustup toolchain list | grep -q "^$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)-" \
    || { note "missing: the pinned Rust toolchain"; missing=1; }
else
  rustup show active-toolchain >/dev/null
fi

# A version requirement CI writes as `1.50` means the newest 1.50.x; a full one means itself.
requirement() {
  case "$1" in
    *.*.*) echo "=$1" ;;
    *) echo "~$1" ;;
  esac
}
installed_crate() { # the version `cargo install` recorded for a crate, or nothing
  cargo install --list 2>/dev/null | sed -n "s/^$1 v\([0-9][^:]*\):$/\1/p"
}
cargo_tool() { # <crate> <version or requirement>
  local crate=$1 want=$2 have
  if [ -z "$want" ]; then
    note "no pinned version found for $crate"
    exit 1
  fi
  have=$(installed_crate "$crate")
  if [ -n "$have" ] && { [ "$have" = "$want" ] || [ "${have#"$want".}" != "$have" ]; }; then
    return
  fi
  if [ "$check" = 1 ]; then
    note "missing: $crate $want${have:+ (have $have)}"
    missing=1
    return
  fi
  note "installing $crate $want${have:+ over $have}"
  cargo install --locked --quiet "$crate" --version "$(requirement "$want")"
}

# System packages: jq parses cargo-gamma's report in tools/preflight.sh and the calls the PR gate
# hook reads.
if ! command -v jq >/dev/null; then
  if [ "$check" = 1 ]; then
    note "missing: jq"; missing=1
  elif [ "$(id -u)" = 0 ] && command -v apt-get >/dev/null; then
    note "installing jq"
    apt-get update -qq && apt-get install -y -qq --no-install-recommends jq >/dev/null
  else
    note "jq is missing and this script installs it only as root with apt; install it by hand"
    exit 1
  fi
fi

cargo_tool cargo-heli "$CARGO_HELI_VERSION"            # every cargo build (AGENTS.md, Commands)
cargo_tool cargo-gamma "$CARGO_GAMMA_VERSION"          # tools/preflight.sh's mutants
cargo_tool cargo-nextest "$(pinned_tool cargo-nextest)"
cargo_tool typos-cli "$(pinned_tool typos-cli)"        # the checks job
cargo_tool taplo-cli "$(pinned_tool taplo-cli)"        # the checks job
cargo_tool lychee "$(pinned_env LYCHEE_VERSION)"       # the checks job's link check
cargo_tool cargo-deny "$(pinned_tool cargo-deny)"      # advisories.yml and deny.toml

# actionlint is a Go program, not a crate; the checks job lints the workflows with it.
actionlint_version=$(pinned_env ACTIONLINT_VERSION)
gobin="$(go env GOPATH 2>/dev/null || echo "$HOME/go")/bin"
if ! { PATH="$gobin:$PATH" actionlint --version 2>/dev/null | head -n 1 | grep -qxE "v?$actionlint_version"; }; then
  if [ "$check" = 1 ]; then
    note "missing: actionlint $actionlint_version"; missing=1
  elif command -v go >/dev/null; then
    note "installing actionlint $actionlint_version"
    GOFLAGS=-mod=mod go install "github.com/rhysd/actionlint/cmd/actionlint@v$actionlint_version"
  else
    note "actionlint needs Go, which is not installed; skipped"
  fi
fi

exit "$missing"
