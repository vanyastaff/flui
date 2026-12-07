#!/usr/bin/env bash
# The cases of .claude/hooks/pr-gate.sh, run by CI's `checks` job: each feeds the hook one call
# as Claude Code sends it and checks the exit code (0 lets the call run, 2 refuses it). The table
# runs twice, with jq on PATH and without it, since the hook reads the call either way.
set -uo pipefail
hook="$(cd "$(dirname "$0")" && pwd)/pr-gate.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failed=0
mode=jq
hook_path=$PATH

# expect <exit code> <case name> <tool name> <tool_input JSON> [<directory the session is in>]
expect() {
  local got call
  call=$(jq -cn --arg tool "$3" --argjson input "$4" '{tool_name: $tool, tool_input: $input}')
  (cd "${5:-$tmp/repo}" && PATH=$hook_path "$hook" >/dev/null 2>&1 <<< "$call")
  got=$?
  if [ "$got" != "$1" ]; then
    echo "::error file=.claude/hooks/pr-gate.sh::$2 ($mode): exit $got, expected $1"
    failed=1
  else
    echo "ok ($mode): $2"
  fi
}
bash_call() { jq -n --arg c "$1" '{command: $c}'; }

# A crate whose formatting the push cases read, and a directory outside any repository.
mkdir -p "$tmp/repo/src" "$tmp/away" "$tmp/with space"
git -C "$tmp/repo" init -q
printf '[package]\nname = "gate"\nversion = "0.0.0"\nedition = "2024"\n' > "$tmp/repo/Cargo.toml"
formatted='pub fn f() -> u8 {\n    1\n}\n'
printf "$formatted" > "$tmp/repo/src/lib.rs"
good="$tmp/good.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nTo follow.\n' > "$good"
reviewed="$tmp/reviewed.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nReviewed at `2b470998f6`.\n' > "$reviewed"
self_rev="$tmp/self-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\n- Verified everything myself.\n' > "$self_rev"
spaced="$tmp/with space/good.md"; cp "$good" "$spaced"
bad="$tmp/bad.md"; printf '## Summary\n\nNo sections.\n' > "$bad"
near="$tmp/near.md"; printf '### Preflight\n\n## Reviewers\n' > "$near"
json="$tmp/pr.json"; jq -n --rawfile b "$bad" '{title: "t", head: "h", base: "main", body: $b}' > "$json"
draft_json="$tmp/draft.json"; jq -n --rawfile b "$bad" '{title: "t", body: $b, draft: true}' > "$draft_json"
prose_draft="$tmp/prose-draft.md"; printf 'Set draft=true later.\n' > "$prose_draft"

# A PATH with every tool the hook uses but jq.
nojq="$tmp/nojq"
mkdir -p "$nojq"
for tool in bash sh cat tr sed grep awk sort head git cargo rustfmt rustup dirname; do
  found=$(command -v "$tool") && ln -sf "$found" "$nojq/$tool"
done

run_table() {
  local pulls='gh api repos/o/r/pulls'
  expect 0 'push, formatted' Bash "$(bash_call 'git push -u origin topic')"
  if command -v cargo >/dev/null 2>&1; then
    printf 'pub fn f()->u8{1}\n' > "$tmp/repo/src/lib.rs"
    expect 2 'push, unformatted' Bash "$(bash_call 'git push -u origin topic')"
    expect 2 'push with -C from elsewhere' Bash "$(bash_call "git -C $tmp/repo push")" "$tmp/away"
    expect 2 'push after cd from elsewhere' Bash "$(bash_call "cd $tmp/repo && git push origin topic")" "$tmp/away"
    expect 0 'push after cd away' Bash "$(bash_call "cd $tmp/away && git push")"
    expect 2 'push piped to tail -n' Bash "$(bash_call 'git push origin topic 2>&1 | tail -n 5')"
    expect 2 'push after commit -n' Bash "$(bash_call 'git commit -n -m x && git push')"
    expect 2 'push on a later line' Bash "$(bash_call $'git status\ngit push')"
    expect 0 'push --dry-run' Bash "$(bash_call 'git push --dry-run origin topic')"
    expect 0 'push --delete' Bash "$(bash_call 'git push origin --delete topic')"
    expect 0 'commit message naming git push' Bash "$(bash_call 'git commit -m "refuse git push when fmt fails"')"
    expect 0 'not a push' Bash "$(bash_call 'git status && echo push')"
    printf "$formatted" > "$tmp/repo/src/lib.rs"
  fi

  expect 2 'create, body file without sections' Bash "$(bash_call "$pulls -f title=t -f head=h -f base=main -F body=@$bad")"
  expect 0 'create, body file with sections' Bash "$(bash_call "$pulls -f title=t -f head=h -f base=main -F body=@$good")"
  expect 0 'create, quoted body file with a space' Bash "$(bash_call "$pulls -f title=t -F body=@\"$spaced\"")"
  expect 2 'create, near-miss headings' Bash "$(bash_call "$pulls -f title=t -F body=@$near")"
  expect 2 'create, inline body without sections' Bash "$(bash_call "$pulls -f title=t -f body='just text'")"
  expect 0 'create, inline body with sections' Bash "$(bash_call "$pulls -f title=t -f body='## Preflight x ## Review to follow'")"
  expect 0 'create, reviewed-at sha in review section' Bash "$(bash_call "$pulls -f title=t -F body=@$reviewed")"
  expect 2 'create, self-authored review without sha' Bash "$(bash_call "$pulls -f title=t -F body=@$self_rev")"
  expect 0 'create, body from $(cat f)' Bash "$(bash_call "$pulls -f title=t -f body=\"\$(cat $good)\"")"
  expect 0 'create, body from stdin' Bash "$(bash_call "cat $good | $pulls -f title=t -F body=@-")"
  expect 2 'create, --input without sections' Bash "$(bash_call "$pulls --input $json")"
  expect 0 'create, draft' Bash "$(bash_call "$pulls --input $draft_json")"
  expect 0 'create, -F draft=true' Bash "$(bash_call "$pulls -f title=t -F draft=true -F body=@$bad")"
  expect 2 'create, draft=true only in prose' Bash "$(bash_call "$pulls -f title=t -F body=@$prose_draft")"
  expect 2 'create, --method=POST, quoted endpoint' Bash "$(bash_call "gh api --method=POST 'repos/o/r/pulls' -F body=@$bad")"
  expect 0 'list pulls' Bash "$(bash_call "gh api 'repos/o/r/pulls?state=open'")"
  expect 0 'list pulls, GET with fields' Bash "$(bash_call "gh api -X GET repos/o/r/pulls -f state=open")"
  expect 0 'list pulls, --method=GET with fields' Bash "$(bash_call "gh api --method=GET repos/o/r/pulls -f state=open")"
  expect 0 'edit one pull title without body' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -f title=new")"
  expect 2 'edit one pull with bad body' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -F body=@$bad")"
  expect 2 'edit one pull with self-authored review' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -F body=@$self_rev")"
  expect 0 'edit one pull with reviewed-at sha' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -F body=@$reviewed")"
  expect 0 'review of one pull' Bash "$(bash_call "gh api repos/o/r/pulls/12/reviews -f event=COMMENT")"
  expect 2 'gh pr create without sections' Bash "$(bash_call "gh pr create --title t --body x")"
  expect 0 'gh pr create, body file with sections' Bash "$(bash_call "gh pr create --title t --body-file $good")"
  expect 0 'gh pr create --draft' Bash "$(bash_call "gh pr create --title t --body x --draft")"
  expect 0 'gh pr edit title only' Bash "$(bash_call "gh pr edit 12 --title new")"
  expect 2 'gh pr edit with bad body' Bash "$(bash_call "gh pr edit 12 --body-file $bad")"
  expect 2 'gh pr edit with self-authored review' Bash "$(bash_call "gh pr edit 12 --body-file $self_rev")"
  expect 0 'gh pr edit with reviewed-at sha' Bash "$(bash_call "gh pr edit 12 --body-file $reviewed")"
  expect 2 'graphql createPullRequest without sections' Bash "$(bash_call "gh api graphql -f query='mutation { createPullRequest(input: {body: \"x\"}) { pullRequest { id } } }'")"
  expect 2 'MCP create without sections' mcp__github__create_pull_request '{"title":"t","body":"text"}'
  expect 2 'MCP create with empty review' mcp__github__create_pull_request '{"title":"t","body":"## Preflight\n## Review\n"}'
  expect 0 'MCP create with reviewed-at sha' mcp__github__create_pull_request '{"title":"t","body":"## Preflight\nNone.\n## Review\nReviewed at `1234567`.\n"}'
  expect 2 'MCP update with bad body' mcp__github__update_pull_request '{"pullNumber":12,"body":"## Summary\nNo sections.\n"}'
  expect 0 'MCP update title only' mcp__github__update_pull_request '{"pullNumber":12,"title":"new"}'
  expect 0 'MCP draft' mcp__github__create_pull_request '{"title":"t","body":"text","draft":true}'
  expect 0 'another tool' Read '{"file_path":"/x"}'
}

run_table
mode=raw
hook_path=$nojq
run_table
exit "$failed"
