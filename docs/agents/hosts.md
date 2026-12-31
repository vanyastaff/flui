# Hosts, the platform contract and the runtime

For `flui-native`, `flui-platform`, `flui-system`, `flui-webview`, `flui-video`, `flui-app` and `flui-runtime`. [rust](rust.md)
applies too; [`AGENTS.md`](../../AGENTS.md) says what "Rules a reader holds" are.

## Before the change

- A pull request compiles and tests for Linux only (ADR-0370); main type-checks the other backends
  and the nightly run executes them. So a Windows, macOS, iOS, Android or web backend change is
  linted by hand for its target (the `cross-typecheck` and `wasm-check` rows of
  [testing](../testing.md#ci-jobs-and-their-local-commands)) or by `gh workflow run CI --ref <branch>`,
  and a Windows or macOS one runs `cargo heli nextest run -p flui-native` where that host is at hand.
- The body names the platforms the change still needs a run on. The owner starts the nightly run, or one
  `lane` of it, on a branch by hand (Actions, "Nightly platforms", "Run workflow"); an agent does not.
- **Status lives in the sources:** `crates/flui-native/platform-parity.toml`, `platform-support.toml`
  and [gaps](../gaps.md), never a status line in an ADR, a spec or an `ARCHITECTURE.md`. A row is ✅
  only after a run on that platform. `docs/platform-parity.md` is rendered from the first with
  `FLUI_OVERWRITE=1 cargo test -p flui-native --lib parity_document_matches_its_source`, not edited. In
  a section marked `held_nightly` a cell that claims support names the test its nightly runner passes
  (`nightly`) or why there is none (`unheld`); a test holds both, and the night is told as red where
  a test named there did not pass on its host (`tools/nightly-tests.sh <run id>`).

## Rules a reader holds

- **Policy lives at the seam.** A limit, a normalization or a version floor one backend holds is held
  by every backend, headless included.
- **Edges.** Among the libraries only `flui-app` depends on `flui-native`, the core host (ADR-0082),
  whose public paths name no OS binding on any target it builds for (ADR-0151 §8) and whose modules
  import in the one direction ADR-0151 §10 gives. `flui-runtime` has no host, backend or GPU edge
  (ADR-0083).
- **Every OS entry** into `flui-native` or a capability crate (an `extern` fn, an Objective-C or COM
  method, an AccessKit handler, a closure handed to the OS) is a constant or one call of
  `flui_foundation::panic::os_entry` (`owner::panic_boundary::os_entry` in `flui-native`), or of an
  adapter in its file that is (ADR-0151 §16).
- **A capability crate** (`flui-system`, `flui-webview`, `flui-video`), outside its tests and `testing` kit, names the window through
  the seam's `WindowRef`, never `PlatformWindow`, and names no contract item outside the seam
  (ADR-0153 item 5): each such name widens the surface that has to version with the contract.
- **The development agent** is reached from a runtime path (the drain, a frame, an owner turn, input,
  settlement, a close, the runtime's drop) only through `ui_runtime::agent_side::AgentSide`, and only
  `AgentWindowSource::dev_agent` names `UiRuntime::dev_agent_window`. State an agent's read leaves
  with a lower crate (the tree `flui-semantics` keeps) is held there behind a trait object the read
  makes. A direct call, or a field of the concrete type a runtime path updates, links the agent
  into every release binary (ADR-0402).
- **Tests of `flui-native`.** The tests of a feature's model and of a platform file's pure part sit
  beside them as `pub(crate)` modules, so they run on Linux; its `tests/` keeps the conformance table
  and the recordings of native traces.
- **What the OS does is read, not recalled:** a claim about an API's behaviour cites its
  documentation or a run, and event translation is tested on recorded events, not only on made-up
  ones.
