# What is in `.claude/`

For whoever changes this directory; no session needs it to do its work.

- **`settings.json`** enables the rust-studio plugin and turns off five of its prompts: the recall of
  memory notes, the nudge toward its own skills, its handoff and memory-capture reminders, and the
  process lines of its session-start briefing, which keeps only the facts it detects about the
  workspace. That last switch needs rust-studio 0.63.0 or later. A value a contributor saved through
  `/plugin` wins over this file.
- **`rules/`** tells the session, when it reads a file a rule's `paths` match, to read that area's file of
  [`docs/agents/`](../docs/agents/). The text stays there, where every runtime reads it. Three other
  shapes do not work: an `@import` in a rule loads at session start whatever its `paths` (Claude Code
  2.1.357), a symlink becomes a text file in a Windows checkout, and an `AGENTS.md` in a subdirectory is
  not read beside a root `CLAUDE.md`.
- **`hooks/pr-gate.sh`** (`PreToolUse`) refuses a `git push` while `cargo fmt --all --check` finds
  unformatted files or `tools/prose-check.sh` fails on `HEAD` against `origin/main`, and a pull request
  created or its body updated without `## Preflight` and `## Review` or without one of the accepted lines
  under `## Review` ([list](../docs/agents/review.md#what--review-says)); a draft passes when `draft` is
  set on the call. It runs no model and splits a command on unquoted shell operators, so a push inside
  `bash -c` is not seen. CI runs its cases, with jq and without (`pr-gate.test.sh`).
- **`hooks/session-start.sh`** (`SessionStart`) runs [`tools/cloud-setup.sh`](../tools/cloud-setup.sh) in a
  cloud session only (`CLAUDE_CODE_REMOTE`). It installs what `tools/preflight.sh` and the `checks` job
  need, except zizmor, at the versions CI pins; `cargo-gamma`, which no CI job runs, is pinned in the
  script. A cloud session reaches crates.io and not GitHub's release downloads, so the first session of an
  environment builds them from source for several minutes; later ones find them installed.
- **`agents/`**: `Explore` replaces the built-in one, which otherwise runs on the session's model.
  `flutter-reference` and `check-runner` start without `CLAUDE.md` and `AGENTS.md` (`omitClaudeMd`).
  `check-runner` keeps its prompt cache for an hour, since a build outlasts the default five minutes.
- **`workflows/`**: [`review-before-merge.js`](workflows/review-before-merge.js) and
  [`architecture-tournament.js`](workflows/architecture-tournament.js), each with its test beside it and
  its arguments at its top. A workflow a session writes for one task aims for fewer than five agents
  (`workflowSizeGuideline`); a saved one sets its own size.
- **`skills/preflight`** is the order of steps around `tools/preflight.sh`.
- **`routines/weekly-sweep.md`** is what a weekly task in the owner's account runs: duplicates and
  contradictions on `main`, and what changed in FLUI's libraries, other frameworks and published work. It
  writes a list and changes nothing in the repository.
