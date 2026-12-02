#!/usr/bin/env bash
# Claude Code SessionStart hook: in a cloud session, installs the tools the checks and
# tools/preflight.sh run (tools/cloud-setup.sh). On a contributor's own machine it does nothing.
# It runs before the session's first turn, so the tools are there when the agent first calls
# them; once they are installed the run is a version check of under a second.
set -euo pipefail

if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

cd "${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel)}"
tools/cloud-setup.sh >&2

# actionlint goes to Go's bin directory, which the session's PATH may lack.
if [ -n "${CLAUDE_ENV_FILE:-}" ] && command -v go >/dev/null; then
  echo "export PATH=\"$(go env GOPATH)/bin:\$PATH\"" >> "$CLAUDE_ENV_FILE"
fi

# heli's daemon schedules every cargo the session runs (AGENTS.md, Commands).
cargo heli ensure >&2
