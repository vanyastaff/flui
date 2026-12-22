# ADR-0483: A pull request renders the workspace's documentation with warnings denied

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-22
- **Supersedes:** [ADR-0375](ADR-0375-before-the-first-release-a-pull-request-runs-a-fixed-gate-and-no-api-contract-gate.md)
  §1 only for the list of jobs a pull request runs: `doc` joins `clippy` and `test`
- **Related:** [ADR-0376](ADR-0376-ci-decides-its-lane-in-the-workflow-and-a-pull-request-names-no-expectations.md)
  (the shell steps that pick the lane and check its jobs)

## Context and problem statement

A pull request that compiles anything runs one fixed gate, `deps`, `clippy` and `test`, and main
runs every other job after the merge (ADR-0375). The reason was that those other jobs found nothing
`clippy` and `test` did not. For `doc`, which renders every crate's documentation with private
items and warnings denied, that no longer holds:

| Fact | Value |
|---|---|
| Red `CI` runs of pushes to main, 2026-12-15 to 2026-12-22 | the last 70 read |
| of them, `doc` failed | 63 |
| of them, `doc` was the only job that failed | 8 |
| `doc` on a runner without a cache | 5 to 7 minutes |
| `clippy` and the longest part of `test` on the same runs | 14 minutes, 15 to 60 minutes |

The links named an item since renamed or moved, or one compiled only for tests. No lint of
`rustc` or clippy reads those links. Which job tells the author before the merge?

## Decision drivers

- A main that is red for one known reason hides the next: the GPU part of `test` outgrew its time
  limit in the same days, behind the same red mark.
- The gate stays the same for every pull request that compiles (ADR-0375): no job depends on what
  the diff touches.
- A pull request waits for its longest job, so a job shorter than `clippy` adds runner minutes and
  no waiting.

## Considered options

1. `doc` stays on main, and a break is fixed forward.
2. `doc` runs on every pull request that compiles.
3. `doc` runs over the crates a pull request changes.
4. `tools/preflight.sh` renders the documentation, and CI stays as it is.

## Decision

Chosen option: 2, because `doc` is the one job of main that fails where `clippy` and `test` pass
week after week, and it ends before either of them.

A pull request that compiles anything runs `checks`, `plan`, `deps`, `clippy`, `test` and `doc`.
`doc` starts once `plan` has picked the lane, beside `clippy` and `test`, and the `ci` job requires
it on the `wide` lane. Its `cargo semver-checks` report reads the commit before a push and runs on a
push to main alone.

### Consequences

- Good, because a broken link fails the pull request that breaks it, where its author still has the
  rename in mind.
- Good, because main's red mark again means something a pull request could not see.
- Bad, because every pull request takes one more runner for 5 to 7 minutes.
- Neutral, because every other job keeps ADR-0375's rule: in these runs none of the jobs only main
  runs failed without `doc` failing beside it.

### Confirmation

- The `ci` job of `.github/workflows/ci.yml` fails a `wide` run in which `doc` did not succeed.

## Pros and cons of the options

### 1. `doc` stays on main

- Good, because a pull request takes no more runners.
- Bad, because of the measurements above: the fix forward came and the next rename broke it again.

### 2. `doc` on every pull request that compiles

- Good, because the gate stays the same for every change.
- Bad, because of the runner minutes.

### 3. `doc` over the changed crates

- Good, because it renders less.
- Bad, because a renamed item breaks the links of the crates that depend on it, which the diff does
  not list, and because the gate would again depend on the diff.

### 4. The preflight renders the documentation

- Good, because the author sees it before the push.
- Bad, because the preflight is run by hand and nothing fails when it is not.
