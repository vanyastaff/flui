#!/usr/bin/env bash
# The cases of .claude/hooks/pr-gate.sh, run by CI's `checks` job: each feeds the hook one call
# as Claude Code sends it and checks the exit code (0 lets the call run, 2 refuses it). The table
# runs twice, with jq on PATH and without it, since the hook reads the call either way.
set -uo pipefail
hook_dir="$(cd "$(dirname "$0")" && pwd)"
hook="$hook_dir/pr-gate.sh"
repo_root="$(cd "$hook_dir/../.." && pwd)"
tmp=$(mktemp -d) || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "$tmp"' EXIT
failed=0
mode=jq
hook_path=$PATH
no_jq_env=0

# expect <exit code> <case name> <tool name> <tool_input JSON> [<directory the session is in>]
expect() {
  local got call
  call=$(jq -cn --arg tool "$3" --argjson input "$4" '{tool_name: $tool, tool_input: $input}')
  (cd "${5:-$tmp/repo}" && PATH=$hook_path PR_GATE_NO_JQ=$no_jq_env "$hook" >/dev/null 2>&1 <<< "$call")
  got=$?
  if [ "$got" != "$1" ]; then
    echo "::error file=.claude/hooks/pr-gate.sh::$2 ($mode): exit $got, expected $1"
    failed=1
  else
    echo "ok ($mode): $2"
  fi
}
bash_call() { jq -n --arg c "$1" '{command: $c}'; }

# A crate whose formatting and prose check the push cases read, and a directory outside any repo.
mkdir -p "$tmp/repo/src" "$tmp/repo/tools" "$tmp/away" "$tmp/with space" || exit 1
cp "$repo_root/tools/prose-check.sh" "$tmp/repo/tools/prose-check.sh" || exit 1
git -C "$tmp/repo" init -q || exit 1
git -C "$tmp/repo" config user.email test@example.com || exit 1
git -C "$tmp/repo" config user.name test || exit 1
git -C "$tmp/repo" config commit.gpgsign false || exit 1
printf '[package]\nname = "gate"\nversion = "0.0.0"\nedition = "2024"\n' > "$tmp/repo/Cargo.toml"
formatted='pub fn f() -> u8 {\n    1\n}\n'
printf "$formatted" > "$tmp/repo/src/lib.rs"
git -C "$tmp/repo" add Cargo.toml src/lib.rs tools/prose-check.sh || exit 1
git -C "$tmp/repo" commit -q -m "base" || exit 1
base_sha=$(git -C "$tmp/repo" rev-parse HEAD) || exit 1
git -C "$tmp/repo" update-ref refs/remotes/origin/main "$base_sha" || exit 1

good="$tmp/good.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nTo follow.\n' > "$good"
reviewed="$tmp/reviewed.md"; printf '## Summary\n\nMentions `## Review` in prose.\n\n## Preflight\n\nNone.\n\n## Review\n\nReviewed at `2b470998f6`.\n' > "$reviewed"
workflow_rev="$tmp/workflow-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nRead (change) at 496dd9b8331e8eb7648e758402213c3c2c9d5642 (base 687d2262958f).\n\nThe judge confirmed no finding.\n' > "$workflow_rev"
docs_rev="$tmp/docs-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nDocumentation only\n' > "$docs_rev"
unavail_rev="$tmp/unavail-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nIndependent read unavailable: subagent limit.\n' > "$unavail_rev"
no_read_rev="$tmp/no-read-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nNo independent read: a rename the compiler checks.\n' > "$no_read_rev"
no_reason_rev="$tmp/no-reason-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\nNo independent read:\n\n## Notes\n\nNone.\n' > "$no_reason_rev"
self_rev="$tmp/self-rev.md"; printf '## Summary\n\n## Preflight\n\nNone.\n\n## Review\n\n- Verified appending to DrawSegment; easy to follow.\n\n## Notes\n\nTo follow.\n' > "$self_rev"
code_span_fake="$tmp/code-span-fake.md"; printf 'Update `## Preflight` and `## Review` sections.\n' > "$code_span_fake"
nested_fence_fake="$tmp/nested-fence-fake.md"
cat <<'EOF' > "$nested_fence_fake"
## Summary

````markdown
```rust
## Preflight
## Review
To follow.
```
````
EOF
spaced="$tmp/with space/good.md"; cp "$good" "$spaced"
bad="$tmp/bad.md"; printf '## Summary\n\nNo sections.\n' > "$bad"
near="$tmp/near.md"; printf '### Preflight\n\n## Reviewers\n' > "$near"
json="$tmp/pr.json"; jq -n --rawfile b "$bad" '{title: "t", head: "h", base: "main", body: $b}' > "$json"
good_json="$tmp/good-pr.json"; jq -n --rawfile b "$workflow_rev" '{title: "t", body: $b}' > "$good_json"
draft_json="$tmp/draft.json"; jq -n --rawfile b "$bad" '{title: "t", body: $b, draft: true}' > "$draft_json"
prose_draft="$tmp/prose-draft.md"; printf 'Set draft=true later.\n' > "$prose_draft"
mkdir -p "$tmp/sub"
cp "$reviewed" "$tmp/sub/pr.md"
cp "$json" "$tmp/sub/bad.json"

# A PATH with every tool the hook uses but jq.
nojq="$tmp/nojq"
mkdir -p "$nojq"
for tool in env bash sh cat tr sed grep awk sort head git cargo rustfmt rustup dirname; do
  found=$(command -v "$tool") && ln -sf "$found" "$nojq/$tool" 2>/dev/null || true
done

run_table() {
  local pulls='gh api repos/o/r/pulls'
  expect 0 'push, formatted and clean prose' Bash "$(bash_call 'git push -u origin topic')"

  # Test tools/prose-check.sh refusal and recovery on git push.
  mkdir -p "$tmp/repo/changelog.d"
  printf '### Added\n\n- Entry.\n' > "$tmp/repo/changelog.d/stage1-2d-pipeline.md"
  git -C "$tmp/repo" add changelog.d/stage1-2d-pipeline.md && git -C "$tmp/repo" commit -q -m "bad slug"
  expect 2 'push, process-marker filename caught by prose-check' Bash "$(bash_call 'git push -u origin topic')"
  git -C "$tmp/repo" reset -q --hard "$base_sha"
  mkdir -p "$tmp/repo/changelog.d"
  printf '### Added\n\n- Clean entry.\n' > "$tmp/repo/changelog.d/2d-pipeline-primitives.md"
  git -C "$tmp/repo" add changelog.d/2d-pipeline-primitives.md && git -C "$tmp/repo" commit -q -m "good slug"
  expect 0 'push, clean changelog filename passes prose-check' Bash "$(bash_call 'git push -u origin topic')"
  git -C "$tmp/repo" reset -q --hard "$base_sha"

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
  expect 2 'create, headings only inside code spans' Bash "$(bash_call "$pulls -f title=t -F body=@$code_span_fake")"
  expect 2 'create, headings inside 4-backtick outer fence' Bash "$(bash_call "$pulls -f title=t -F body=@$nested_fence_fake")"
  expect 2 'create, -f draft=true only inside title value' Bash "$(bash_call "$pulls -f title='mention -f draft=true' -f body='bad'")"
  expect 2 'create, inline body without sections' Bash "$(bash_call "$pulls -f title=t -f body='just text'")"
  expect 0 'create, inline body with sections' Bash "$(bash_call "$pulls -f title=t -f body='## Preflight x ## Review to follow'")"
  expect 0 'create, reviewed-at sha with backticked ## Review in summary' Bash "$(bash_call "$pulls -f title=t -F body=@$reviewed")"
  expect 0 'create, review-before-merge Read (change) at sha' Bash "$(bash_call "$pulls -f title=t -F body=@$workflow_rev")"
  expect 2 'create, a bare Documentation only names no reason' Bash "$(bash_call "$pulls -f title=t -F body=@$docs_rev")"
  expect 0 'create, Independent read unavailable exemption' Bash "$(bash_call "$pulls -f title=t -F body=@$unavail_rev")"
  expect 0 'create, No independent read with its reason' Bash "$(bash_call "$pulls -f title=t -F body=@$no_read_rev")"
  expect 2 'create, No independent read without a reason' Bash "$(bash_call "$pulls -f title=t -F body=@$no_reason_rev")"
  expect 2 'create, No independent read with the placeholder' Bash "$(bash_call "$pulls -f title=t -f body='## Preflight x ## Review No independent read: <reason>'")"
  expect 2 'create, self-authored review with depending/to-follow substrings and trailing Notes' Bash "$(bash_call "$pulls -f title=t -F body=@$self_rev")"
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
  expect 2 'edit one pull with quoted body field' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -f 'body=bad'")"
  expect 2 'edit one pull with --input bad body' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 --input $json")"
  expect 0 'edit one pull with --input good body' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 --input $good_json")"
  expect 0 'edit one pull with --input draft' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 --input $draft_json")"
  expect 2 'edit one pull with self-authored review' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -F body=@$self_rev")"
  expect 0 'edit one pull with reviewed-at sha' Bash "$(bash_call "gh api -X PATCH repos/o/r/pulls/12 -F body=@$reviewed")"
  expect 0 'review of one pull' Bash "$(bash_call "gh api repos/o/r/pulls/12/reviews -f event=COMMENT")"
  expect 2 'gh pr create without sections' Bash "$(bash_call "gh pr create --title t --body x")"
  expect 0 'gh pr create, body file with sections' Bash "$(bash_call "gh pr create --title t --body-file $good")"
  expect 0 'gh pr create after cd to subdirectory with relative --body-file' Bash "$(bash_call "cd $tmp/sub && gh pr create --title t --body-file pr.md")" "$tmp/away"
  expect 0 'gh pr create with branch ending in -F and $quoted --body' Bash "$(bash_call "gh pr create --head topic-F --title t --body \$'## Preflight\n\nNone.\n\n## Review\n\nTo follow.'")"
  expect 0 'gh pr create with Claude Code heredoc containing quotes and pipes' Bash "$(bash_call $'gh pr create --title "t" --body "$(cat <<\'EOF\'\n## Summary\n\nFixes "foo | bar" and don\'t.\n\n## Preflight\n\nNone.\n\n## Review\n\nRead (change) at 496dd9b8331e.\nEOF\n)"')"
  expect 0 'gh pr create with stdin heredoc -F -' Bash "$(bash_call $'gh pr create --title "t" -F - <<\'EOF\'\n## Preflight\n\nNone.\n\n## Review\n\nTo follow.\nEOF')"
  expect 0 'gh pr create --draft' Bash "$(bash_call "gh pr create --title t --body x --draft")"
  expect 0 'gh pr edit title mentioning -b and ## Review' Bash "$(bash_call "gh pr edit 12 --title 'hooks: gate -b and ## Review'")"
  expect 0 'gh pr edit title mentioning -b with valid --body' Bash "$(bash_call "gh pr edit 12 --title 'hooks: gate -b and ## Review' --body \$'## Preflight\n\nNone.\n\n## Review\n\nReviewed at 2b470998f6.'")"
  expect 2 'gh pr edit title with fake sections and bad -b' Bash "$(bash_call "gh pr edit 12 --title '## Preflight x ## Review to follow' -b 'wip'")"
  expect 2 'gh pr edit with bad body' Bash "$(bash_call "gh pr edit 12 --body-file $bad")"
  expect 2 'gh pr edit with short -b bad body' Bash "$(bash_call "gh pr edit 12 -b 'wip'")"
  expect 2 'gh pr edit with self-authored review' Bash "$(bash_call "gh pr edit 12 --body-file $self_rev")"
  expect 0 'gh pr edit with spaced --body-file' Bash "$(bash_call "gh pr edit 12 --body-file \"$spaced\"")"
  expect 0 'gh pr edit reading stdin via -F -' Bash "$(bash_call "cat $reviewed | gh pr edit 12 -F -")"
  expect 0 'gh pr edit with multiline --body and table pipe' Bash "$(bash_call $'gh pr edit 12 --body "## Targets\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n## Preflight\n\nNone.\n\n## Review\n\nReviewed at `2b470998f6`."')"
  expect 2 'edit one pull after cd with relative --input bad.json' Bash "$(bash_call "cd $tmp/sub && gh api -X PATCH repos/o/r/pulls/12 --input bad.json")" "$tmp/away"
  expect 2 'graphql createPullRequest without sections' Bash "$(bash_call "gh api graphql -f query='mutation { createPullRequest(input: {body: \"x\"}) { pullRequest { id } } }'")"
  expect 0 'graphql createPullRequest with valid body' Bash "$(bash_call "gh api graphql -f query='mutation { createPullRequest(input: {body: \"## Preflight\\n\\nNone.\\n\\n## Review\\n\\nReviewed at 2b470998f6.\"}) { pullRequest { id } } }'")"
  expect 2 'graphql updatePullRequest with bad body' Bash "$(bash_call "gh api graphql -f query='mutation { updatePullRequest(input: {pullRequestId: \"1\", body: \"x\"}) { pullRequest { id } } }'")"
  expect 0 'graphql updatePullRequest with valid body' Bash "$(bash_call "gh api graphql -f query='mutation { updatePullRequest(input: {pullRequestId: \"1\", body: \"## Preflight\\n\\nNone.\\n\\n## Review\\n\\nRead (change) at 496dd9b8331e.\"}) { pullRequest { id } } }'")"
  expect 0 'graphql updatePullRequest title containing body: colon' Bash "$(bash_call "gh api graphql -f query='mutation { updatePullRequest(input: {pullRequestId: \"1\", title: \"fix body: layout\"}) { pullRequest { id } } }'")"
  expect 0 'graphql updatePullRequest title only' Bash "$(bash_call "gh api graphql -f query='mutation { updatePullRequest(input: {pullRequestId: \"1\", title: \"t\"}) { pullRequest { id } } }'")"
  expect 2 'MCP create without sections' mcp__github__create_pull_request '{"title":"t","body":"text"}'
  expect 2 'MCP create with escaped draft:true inside body string' mcp__github__create_pull_request '{"title":"t","body":"Fixes \"draft\": true handling"}'
  expect 2 'MCP create with empty review' mcp__github__create_pull_request '{"title":"t","body":"## Preflight\n## Review\n"}'
  expect 0 'MCP create with escaped body:false in title and valid body' mcp__github__create_pull_request '{"title":"Fix \"body\": false","body":"## Preflight\nNone.\n## Review\nReviewed at `1234567`.\n"}'
  expect 0 'MCP update title mentioning escaped body key' mcp__github__update_pull_request '{"pullNumber":12,"title":"docs: clarify \"body\": \"...\" field"}'
  expect 2 'MCP update with bad body' mcp__github__update_pull_request '{"pullNumber":12,"body":"## Summary\nNo sections.\n"}'
  expect 2 'MCP update wiping body empty' mcp__github__update_pull_request '{"pullNumber":12,"body":""}'
  expect 0 'MCP update with valid Read (change) body' mcp__github__update_pull_request '{"pullNumber":12,"body":"## Preflight\nNone.\n## Review\nRead (change) at 1234567.\n"}'
  expect 0 'MCP update title only' mcp__github__update_pull_request '{"pullNumber":12,"title":"new"}'
  expect 0 'MCP draft' mcp__github__create_pull_request '{"title":"t","body":"text","draft":true}'
  expect 0 'another tool' Read '{"file_path":"/x"}'
}

run_table
# On MSYS2/Windows without symlink privileges, ln -sf copies bash.exe without msys-2.0.dll; only
# switch to the isolated $nojq PATH when bash executes cleanly under it.
if PATH=$nojq bash -c ':' >/dev/null 2>&1; then
  mode=raw
  hook_path=$nojq
  run_table
else
  mode=raw
  no_jq_env=1
  run_table
fi
exit "$failed"
