# ADR-0570: Every library crate of the workspace is a directory of `crates/`, and its kind is read from its manifest

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0088](ADR-0088-official-packages-sdk-and-facade.md) §1 only (the `packages/` directory; an official package stays a member of the root workspace with `tier-kind = "official"`)
- **Related:** [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md) (defines `tier`, `tier-kind` and `order`), [ADR-0154](ADR-0154-capability-crates.md) (the capability kind, which never had a directory of its own)

## Context and problem statement

The workspace kept its library crates in two directories. `crates/` held 26 of them, and
`packages/` held the four official packages (`flui-material`, `flui-cupertino`, `flui-devtools`,
`flui-hot-reload`). ADR-0088 §1 moved a crate into `packages/` in the change that ported it onto
`flui-sdk`, so the directory showed how far that port had come. The port is finished, and three
facts now stand against the second directory:

| Fact | Evidence |
|------|----------|
| The kind of a crate is already a manifest key | `[package.metadata.flui] tier-kind = "official"` in each of the four manifests |
| The directory and the tier disagree | `flui-system` has `tier = "pkg"` beside the official packages and lives in `crates/` |
| Every path rule was written twice | the perf baseline globs, the docs lane of `ci.yml`, the review path filters, `.claude/rules/`, the heap report's path roots and the inspector's framework test each named both directories |

Where does a library crate of this workspace live, and what says which kind it is?

## Decision drivers

- One source per fact: a kind stated by a manifest key is not stated again by a path.
- A contributor finds a crate by its name, without knowing its kind first.
- A glob over the library crates is one pattern.

## Considered options

1. One flat directory: every library crate is `crates/<package name>/`.
2. Keep `packages/` and move `flui-system` into it, so the directory equals the `pkg` tier.
3. A directory for each tier (`crates/values/…`, `crates/hosts/…`).

## Decision

Chosen option: 1, because the manifest already holds the kind and a flat list is the layout Cargo
workspaces of this size settle on.

- Every library crate of the workspace is `crates/<package name>/`, the directory named as the
  package is. The `flui` facade is the root package. An example is a member under `examples/`, a
  tool under `tools/`.
- A crate's tier and kind are the `tier`, `tier-kind` and `order` of its
  `[package.metadata.flui]`, and nothing else. No rule, glob or test reads a kind from a path.
- The members list of the root `Cargo.toml` stays grouped by tier, in each crate's `order`.
- A crate that changes tier or kind edits its manifest and its line of the members list. It does
  not move.

### Consequences

- Good, because a path rule names one directory, and the six doubled rules of the table are single.
- Good, because the tier of `flui-system` and its directory no longer disagree.
- Bad, because the directory listing no longer sets the official packages apart; the members list
  of the root `Cargo.toml` and [docs/crates.md](../crates.md) do.
- Bad, because a path dependency on a checkout of this repository that named
  `packages/flui-material` names `crates/flui-material` now.
- Neutral, because the dependency rules of ADR-0081 and ADR-0088 §2 are unchanged: they always
  read the manifest keys.

### Confirmation

- `the_list_of_crates_is_the_workspaces` in `crates/flui-foundation/src/trail.rs` reads the members
  list and accepts a library crate under `crates/` alone, so a member added under another
  directory fails it until `FRAMEWORK_CRATES` and this record are changed together.
- `the_repository_skills_pass_the_lint` in `crates/flui-cli/src/skills.rs` finds a package's skills
  under `crates/*/skills`.
- `flui run`'s reload package is found at `crates/flui-hot-reload` of a facade checkout
  (`crates/flui-cli/src/commands/run/dev_dylib.rs`, `reload_source`, with its tests).

## Pros and cons of the options

### 1. One flat directory

- Good, because the name of a crate is its path, and a kind changes without a move.
- Good, because it is the layout rust-analyzer uses and its author recommends for workspaces
  between ten thousand and a million lines: a flat `crates/` whose directory names equal the crate
  names, since a tree of crates drifts from the dependency graph it tries to show.
- Bad, because thirty entries are read as one list.

### 2. `packages/` equal to the `pkg` tier

- Good, because the official packages and the capability crates are seen apart from the core.
- Bad, because the kind stays written twice, and a crate that changes kind must also move, which
  rewrites every path that names it.
- Bad, because every path rule keeps two patterns.

### 3. A directory for each tier

- Good, because the listing shows the tier order.
- Bad, because a change of tier moves a crate, and relative paths between crates gain a level.
- Bad, because the tier order is already the order of the members list.

## More information

- Alex Kladov, "Large Rust Workspaces", 2021:
  <https://matklad.github.io/2021/08/22/large-rust-workspaces.html>.
- Revisit when the official packages leave this repository for one of their own: they then have
  no directory here at all.
