# CI, tools, manifests and agent files

For `.github/`, `tools/`, `.claude/`, the Cargo manifests and the configuration files at the root.
[`AGENTS.md`](../../AGENTS.md) says what "Rules a reader holds" are; what each job runs is in
[testing](../testing.md#ci-jobs-and-their-local-commands).

## Before the change

- Of `ci.yml` a pull request runs the `docs` or the `wide` lane and a merge the `wide` one. The full
  lane runs the rest over main every four hours (ADR-0493), the nightly, weekly and store workflows run
  on a schedule, and Perf every night over main and on request (ADR-0572). A change to the steps of a job no pull request runs, or one
  that can move a size (a manifest, `Cargo.lock`, the toolchain, the `flui create` templates), runs on
  its branch first with `gh workflow run <workflow> --ref <branch>`, and the body links the run of the
  head that merges. The nightly platforms are the owner's to start ([hosts](hosts.md)).
- **What a pull request runs is a closed list** (ADR-0493 §3), `.github/pull-request-runs.txt`: each
  workflow it starts, its trigger, its jobs, their matrices and numbers of steps. The list grows only
  when the owner asks for it, because every branch pays for a line of it on each push, and the pull
  request that adds the line quotes the request. A feature's check is a test of its crate, which the
  `test` parts already run. A check that fits no test goes into a job the full lane or a nightly
  workflow already has, never behind a pull request label, and a step that is there takes in nothing
  that lasts more than seconds. The `checks` job compares the list with the workflows;
  `tools/pull-request-runs.sh > .github/pull-request-runs.txt` writes it.
- **Each part of `ci.yml`'s `test` job stays within 20 minutes on a pull request**, judged by the
  median of the last 20 pull-request runs. When a part crosses 20 minutes, tests move to `main`'s
  four-hour full lane in the order [testing](../testing.md#nested-cargo-tests) sets, and any failure
  they find there stays under the one-hour fix-or-revert rule (`AGENTS.md`).

## Rules a reader holds

- **Workflows.** Actions are pinned to a full SHA, cargo runs with `--locked`, and caches are saved on
  `main` only.
- **Exemptions.** A skip in `deny.toml`, a word in `typos.toml` or an entry of `.github/zizmor.yml` says
  why it is right.
- **`wasm-check`** runs the wasm32 tests of each package whose wasm32 dev-dependencies include
  `wasm-bindgen-test`, and of `flui-native`'s `web_browser`, and fails a target that passes no
  assertion, except a lib target beside a `wasm32` one. No pull request runs that shell, so a change
  to it keeps both rules (ADR-0383 §5).
- **Manifests.** A new crate, edge or exception follows [crates](../crates.md#adding-a-new-crate). An
  official package's normal and build dependencies on FLUI are `flui-sdk` and the contract crates
  `flui-platform` and `flui-protocol` (ADR-0088); the framework reaches `flui-hot-reload` only through
  `DevReloadHook` and `DevSceneHook`.
- **`.claude/`.** What each file there does is in [its README](../../.claude/README.md). An agent file
  states what an agent cannot find out for itself ([`AGENTS.md`](../../AGENTS.md), "Changing this
  file").
