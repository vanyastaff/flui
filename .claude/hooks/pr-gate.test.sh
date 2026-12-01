#!/usr/bin/env bash
# The cases of .claude/hooks/pr-gate.sh, run by CI's `checks` job: each feeds the hook one call
# as Claude Code sends it and checks the exit code (0 lets the call run, 2 refuses it).
set -uo pipefail
hook="$(cd "$(dirname "$0")" && pwd)/pr-gate.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failed=0

# expect <exit code> <case name> <tool name> <tool_input JSON>
expect() {
  local got
  jq -n --arg tool "$3" --argjson input "$4" '{tool_name: $tool, tool_input: $input}' \
    | (cd "$tmp/repo" && "$hook" >/dev/null 2>&1)
  got=$?
  if [ "$got" != "$1" ]; then
    echo "::error file=.claude/hooks/pr-gate.sh::$2: exit $got, expected $1"
    failed=1
  else
    echo "ok: $2"
  fi
}
bash_call() { jq -n --arg c "$1" '{command: $c}'; }

# A crate whose formatting the push case reads.
mkdir -p "$tmp/repo/src"
git -C "$tmp/repo" init -q
printf '[package]\nname = "gate"\nversion = "0.0.0"\nedition = "2024"\n' > "$tmp/repo/Cargo.toml"
printf 'pub fn f() -> u8 {\n    1\n}\n' > "$tmp/repo/src/lib.rs"
good="$tmp/good.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nTo follow.\n' > "$good"
bad="$tmp/bad.md"; printf '## Summary\n\nNo sections.\n' > "$bad"
json="$tmp/pr.json"; jq -n --rawfile b "$bad" '{title: "t", head: "h", base: "main", body: $b}' > "$json"
draft_json="$tmp/draft.json"; jq -n --rawfile b "$bad" '{title: "t", body: $b, draft: true}' > "$draft_json"

expect 0 'push, formatted' Bash "$(bash_call 'git push -u origin topic')"
if command -v cargo >/dev/null 2>&1; then
  printf 'pub fn f()->u8{1}\n' > "$tmp/repo/src/lib.rs"
  expect 2 'push, unformatted' Bash "$(bash_call 'git push -u origin topic')"
  expect 2 'push after cd, unformatted' Bash "$(bash_call 'cd . && git push origin topic')"
  expect 2 'push with -C, unformatted' Bash "$(bash_call "git -C $tmp/repo push")"
  expect 0 'push --dry-run, unformatted' Bash "$(bash_call 'git push --dry-run origin topic')"
  expect 0 'push --delete, unformatted' Bash "$(bash_call 'git push origin --delete topic')"
  expect 0 'not a push' Bash "$(bash_call 'git status && echo push')"
  printf 'pub fn f() -> u8 {\n    1\n}\n' > "$tmp/repo/src/lib.rs"
fi

pulls='gh api repos/o/r/pulls'
expect 2 'create, body file without sections' Bash "$(bash_call "$pulls -f title=t -f head=h -f base=main -F body=@$bad")"
expect 0 'create, body file with sections' Bash "$(bash_call "$pulls -f title=t -f head=h -f base=main -F body=@$good")"
expect 2 'create, inline body without sections' Bash "$(bash_call "$pulls -f title=t -f body='just text'")"
expect 0 'create, inline body with sections' Bash "$(bash_call "$pulls -f title=t -f body='## Preflight x ## Review y'")"
expect 2 'create, --input without sections' Bash "$(bash_call "$pulls --input $json")"
expect 0 'create, draft' Bash "$(bash_call "$pulls --input $draft_json")"
expect 0 'create, -F draft=true' Bash "$(bash_call "$pulls -f title=t -F draft=true -F body=@$bad")"
expect 2 'create, explicit POST, quoted endpoint' Bash "$(bash_call "gh api -X POST 'repos/o/r/pulls' -F body=@$bad")"
expect 0 'list pulls' Bash "$(bash_call "gh api 'repos/o/r/pulls?state=open'")"
expect 0 'list pulls, GET with fields' Bash "$(bash_call "gh api -X GET repos/o/r/pulls -f state=open")"
expect 0 'edit one pull' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -F body=@$bad")"
expect 0 'review of one pull' Bash "$(bash_call "gh api repos/o/r/pulls/12/reviews -f event=COMMENT")"
expect 2 'MCP create without sections' mcp__github__create_pull_request '{"title":"t","body":"text"}'
expect 0 'MCP create with sections' mcp__github__create_pull_request '{"title":"t","body":"## Preflight\n## Review\n"}'
expect 0 'MCP draft' mcp__github__create_pull_request '{"title":"t","body":"text","draft":true}'
expect 0 'another tool' Read '{"file_path":"/x"}'
exit "$failed"
