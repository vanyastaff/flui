# CLAUDE.md

The project guide is shared by every agent runtime and lives in one place:

@AGENTS.md

What follows is Claude Code's own. What the settings, hooks, agents, rules and workflows of this
checkout do is in [`.claude/README.md`](.claude/README.md).

## Delegating

The session keeps what needs the whole picture: the decomposition, the design decisions and the last
read of a diff before it is pushed. A handful of tool calls stays in the session too: a spawn spends
tens of thousands of tokens before it reads a line.

A subagent gets the cheapest model and effort that do its job, both named on the spawn; without them it
runs on the session's model.

| Work | `model` | `effort` |
|------|---------|----------|
| Locate code, list callers, pull one fact (`Explore`); a Flutter behaviour with its citation (`flutter-reference`) | `haiku` | `low` |
| Run a named check and report it (`check-runner`); an edit whose shape is settled | `sonnet` | `low` |
| Research across sources, tests for a settled contract, a contained change with a clear end state | `sonnet` | `medium` |
| Implementation that changes behaviour inside an accepted design; the one fresh reader of a change ([brief](docs/agents/review.md#one-reader)) | `opus` | `medium` |
| Design and ADR options; diagnosis of re-entrancy, unwinding, lifetimes or races | `fable` | `high` |

The saved workflows set their own: `review-before-merge` by its `tier`, `architecture-tournament` (rival
designs for a spec's `design.md`) in its script. Work that fails at its row is rerun one row up with
what the failed run found, the last row at `xhigh`. Work a usage limit refuses runs on the next model
down where that model can do it, and otherwise the result names it as not done.

- **A brief is the worker's whole context:** the end state, the check that proves it (a test by name, a
  command and the output expected), the files the worker owns, what is already ruled out.
  `flutter-reference` and `check-runner` start without this file and `AGENTS.md`.
- **A wrong result is a wrong brief.** Before a fan-out the brief runs on one unit; then the brief is
  corrected, not the result.
