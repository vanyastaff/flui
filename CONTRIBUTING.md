# Contributing to FLUI

Welcome! The rules for a change live in two places:

- [`AGENTS.md`](AGENTS.md): how to work (worktrees, commits, pull requests), the local checks, the
  recurring defects to read a change against, and the Definition of Done. It points to the file under
  [`docs/agents/`](docs/agents/) with the rules of the area you change. Written for humans and agents
  alike; `CLAUDE.md` imports it.
- [`docs/adr/`](docs/adr/): the architecture decision records, the cross-crate decisions the code
  follows.

This page covers what those two don't: planning a large change, git hygiene beyond the worktree
rule, and how to report a bug.

## Planning a Large Change

For new features, breaking changes, or architecture shifts, write the shape down before the
code, in this order:

1. **Problem** — what a user cannot do today, with a concrete example.
2. **Alternatives** — at least one you rejected, and why. A decision with no rejected alternative
   has not been decided, only defaulted into.
3. **Contract** — what changes for callers: public API, observable behavior, error cases, edge
   cases.
4. **Reference check** — for render/layout/paint/hit-test/semantics/scheduling changes, how do
   comparable frameworks solve it, and why is this design right for FLUI? Name the test that
   proves it (see [`AGENTS.md`](AGENTS.md)'s Design stance).
5. **Plan** — the dependency-ordered steps, each one shippable.

Put the record where the change is: a feature's design in `docs/plans/specs/<feature>/design.md` while
it is in work, an ADR under `docs/adr/` for a protocol-level or cross-crate contract, the crate's
`ARCHITECTURE.md` for a local one. An `ARCHITECTURE.md` entry is rewritten when its rule changes; a
changed ADR decision is a new ADR that supersedes the old ([`docs/adr/README.md`](docs/adr/README.md)).
A design is read before its code, so it may land on its own; code that makes a decision does not land
without its record.

## Git Hygiene

- Destructive git operations need an explicit go-ahead, because they throw away work that may
  exist nowhere else: `git checkout`, `git reset --hard`, `git stash`, `git push --force`,
  `git branch -D`. Prefer non-destructive alternatives (new branches, new commits, tags).
- Keep your own hooks and signing on: `--no-verify`, `--no-gpg-sign` and equivalents are for
  when the maintainer explicitly asks.
- The repository ships no git hook: CI is the gate. For the answer before a push, run
  `cargo fmt --all`, then clippy and nextest on the crates you changed, one at a time (AGENTS.md,
  "Checking a change"). For any other job, its commands are in `.github/workflows/ci.yml`
  and [`docs/testing.md`](docs/testing.md#ci-jobs-and-their-local-commands).
- `.gitignore` covers what this repository's own builds and workflows write, plus the most
  common editor and OS files. Your own tools stay on your machine: an agent runtime's state goes
  in `.git/info/exclude` (every worktree of the clone shares it) or your global excludes file,
  and an MCP server or language server you want goes in your user-level configuration (for
  Claude Code, `claude mcp add --scope user`).

## Changelog

- A change a consumer would notice adds a fragment, `changelog.d/<branch-slug>.md`, instead of
  editing `CHANGELOG.md`: a Keep a Changelog `###` header and bullets under it. The format,
  naming and link rules are in [`changelog.d/README.md`](changelog.d/README.md), and the
  `checks` job's "Changelog fragments" step enforces them.
- A contributor is a consumer too: a new or changed command or workflow they run gets a
  fragment. Docs-only and CI-only changes need none, and no gate requires one.
- At release the fragments are merged into the `## [Unreleased]` region by hand, as
  `changelog.d/README.md` describes. Renaming `[Unreleased]` to the version stays a manual edit;
  add a fresh, empty `## [Unreleased]` above it in the same commit.

## Reporting Bugs

Open a GitHub issue with:

- Reproduction steps (commands run, OS, Rust version).
- Expected vs. actual behavior.
- Relevant `RUST_LOG=debug` output (or a minimal `tracing` capture).
- Affected crate(s) and commit hash.

For a confirmed regression, add a test that fails on the current `main` first, then fix it. Paste
that test into the issue — it is the reproduction, and it is what stops the bug from coming back.

## Security and Conduct

- Report vulnerabilities privately through the process in [`SECURITY.md`](SECURITY.md).
- Project conduct rules live in [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

## See Also

- [Getting Started](docs/getting-started.md) — toolchain setup and first build
- [Architecture](docs/architecture.md) — frame pipeline + tier DAG
- [Crates Map](docs/crates.md) — per-tier crate inventory and status
- [Testing](docs/testing.md) — quality gates and coverage targets
