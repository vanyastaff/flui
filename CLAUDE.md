# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

The project guide is shared by every agent runtime and lives in one place:

@AGENTS.md

`.claude/settings.json` turns off five rust-studio prompts: the recall of memory notes at
session start and on each prompt, the nudge toward its own skills, its handoff and
memory-capture reminders, and the process lines of its session-start briefing (its protocol,
team of roles, entry skills and "skills first"), so the briefing keeps only the facts it detects
about the workspace. The briefing switch needs rust-studio 0.63.0 or later; on an older install
those lines still appear and, like any other plugin's process, yield to AGENTS.md ("Working
here"). A value a contributor saved for those options through `/plugin` wins over this file.

The same file sets a `PreToolUse` hook, [`.claude/hooks/pr-gate.sh`](.claude/hooks/pr-gate.sh),
that hands two steps back to the agent before CI or a person sees them: a `git push` while
`cargo fmt --all --check` finds unformatted files or `tools/prose-check.sh` fails against
`origin/main`, and a pull request created or its body edited (`gh api`, `gh pr create`,
`gh pr edit`, GraphQL or a GitHub MCP tool) without `## Preflight` and `## Review` sections or
with a `## Review` body that names neither `Reviewed at <sha>` nor an explicit `To follow`,
`Independent read unavailable:` or `docs`-lane skip; a draft passes. It runs no model and reads
a command by its shell segments, so a push inside `bash -c` is not seen. CI runs its cases, with
jq and without (`pr-gate.test.sh`).

A `SessionStart` hook, [`.claude/hooks/session-start.sh`](.claude/hooks/session-start.sh), runs
[`tools/cloud-setup.sh`](tools/cloud-setup.sh) in a Claude Code cloud session only
(`CLAUDE_CODE_REMOTE`): it installs cargo-gamma, cargo-nextest, typos, taplo, lychee,
cargo-deny, actionlint and jq at the versions CI pins, so `tools/preflight.sh` and the `checks`
job's steps run there. A cloud session reaches crates.io but not GitHub release downloads, so the
first session of an environment builds them from source for several minutes; later ones find them
installed.

## Delegating

The session keeps what needs the whole picture: the decomposition, the design decisions and the
last read of a diff before it is pushed. A subagent gets the cheapest model and effort that do
its job, both named on the spawn. Without them a definition's `inherit` runs it on the session
model, and the session's effort does not carry over to another model.

The agents the table names by type are defined in [`.claude/agents/`](.claude/agents/), and
their frontmatter is the source of their model and effort. `Explore` replaces the built-in one,
which otherwise runs on the session's model. `flutter-reference` and `check-runner` start
without this file and AGENTS.md (`omitClaudeMd`), so their brief carries every rule they need;
`check-runner` keeps its prompt cache for an hour, since a build outlasts the default five
minutes. A workflow a session writes for one task aims for fewer than five agents
(`workflowSizeGuideline` in `.claude/settings.json`); a saved workflow sets its own size.

| Work | `model` | `effort` |
|------|---------|----------|
| Locate code, list callers, pull one fact from a file or a page: `Explore`; a Flutter behaviour with its citation: `flutter-reference` | `haiku` | `low` |
| Run a named check and report it: `check-runner`; an edit whose shape is settled (a rename, a move, a changelog fragment, a PR body) | `sonnet` | `low` |
| Research across sources, tests for a settled contract, a contained change with a clear end state | `sonnet` | `medium` |
| A reader of the review before a merge (AGENTS.md, "Before a merge"), whose workflow names the lenses that read on `opus`, none above the change's `tier`; the judge of tests, documents and mechanical changes (`tier: "sonnet"`); the architecture tournament's research | `sonnet` | `high` |
| Implementation that changes behaviour inside an accepted design; the judge of the review before a merge of ordinary code (`tier: "opus"`, the default for a change); a design, attack or revision in the architecture tournament ([`.claude/workflows/architecture-tournament.js`](.claude/workflows/architecture-tournament.js), rival designs for a spec's `design.md`), its red team's two rounds included, which its judge verifies | `opus` | `high` |
| Design and ADR options, the judge of the review before a merge of public API, an ADR, unsafe code, concurrency or architecture (`tier: "fable"`, the default for a design) and of the architecture tournament, any other review against "Recurring defects", diagnosis of re-entrancy, unwinding, lifetimes or races | `fable` | `high` |

Work that fails at its row is rerun one row up with what the failed run found, and the top row
at `xhigh`. Work its model refuses (a usage limit; a runtime that cannot tell a limit from a
skip or a failure treats them alike) runs on the next model down when that model does the work
(an `opus` reader on `sonnet`, the `fable` judge on `opus`), and its result says so; otherwise
the result names it as not done. A row that keeps failing one kind of work is the
row to change. A spawn spends tens
of thousands of tokens before it reads a line, so a handful of tool calls stays in the session.

`fable` is the highest alias a spawn can name. Mythos, where the account has it, is the same
model: a session running on it hands it to a fork, or to a definition's `inherit`.

- **A brief is the worker's whole context.** It states the end state and the check that proves
  it (a test by name, a gate, a command and the output expected), the files the worker owns and
  what is already ruled out. A worker told only what to do stops at the first thing that
  compiles.
- **A wrong result is a wrong brief.** Before a fan-out the brief runs on one unit and that
  result is reviewed; then the brief is corrected and rerun, since a hand patch teaches the
  remaining workers nothing.

## Scheduled work

A weekly scheduled task in the owner's account, not in this repository, runs
[`.claude/routines/weekly-sweep.md`](.claude/routines/weekly-sweep.md): duplicates and
contradictions on `main`, and what changed in FLUI's libraries, other frameworks and published
work. It writes a list for the owner and the coordinator to pick from and changes nothing in the
repository.
