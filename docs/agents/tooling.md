# CI, tools, manifests and agent files

For `.github/`, `tools/`, `.claude/`, the Cargo manifests and the configuration files at the root.
[`AGENTS.md`](../../AGENTS.md) says what "Rules a reader holds" are; what each job runs is in
[testing](../testing.md#ci-jobs-and-their-local-commands).

## Before the change

- Of `ci.yml` a pull request runs only the `docs` or the `wide` lane; main runs the rest, the nightly,
  weekly and store workflows run on a schedule, and Perf only on request. A change to the steps of a job
  no pull request runs, or one that can move a size (a manifest, `Cargo.lock`, the toolchain, the
  `flui create` templates), runs on its branch first with `gh workflow run <workflow> --ref <branch>`,
  and the body links the run of the head that merges. The nightly platforms are the owner's to start
  ([hosts](hosts.md)).
- New checks do not make a pull request wait longer: a heavy one runs nightly on main or on request,
  never by a pull request label.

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
  `DevReloadHook`.
- **`.claude/`.** What each file there does is in [its README](../../.claude/README.md). An agent file
  states what an agent cannot find out for itself ([`AGENTS.md`](../../AGENTS.md), "Changing this
  file").
