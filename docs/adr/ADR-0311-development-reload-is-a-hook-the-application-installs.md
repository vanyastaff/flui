# ADR-0311: Development reload is a hook the application installs

- **Status:** Accepted (2026-11-04)
- **Date:** 2026-11-04
- **Revised:** 2027-01-01: Confirmation names `app::hot_reload::tests` directly.
- **Superseded-by:** [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  for the `xtask globals`, `xtask reach` and `xtask workspace` gates only (Decision, Confirmation):
  the rule stands and its reader confirms it.
  [ADR-0375](ADR-0375-before-the-first-release-a-pull-request-runs-a-fixed-gate-and-no-api-contract-gate.md)
  for the `xtask send-positions` gate only (Confirmation): the rule stands and its reader confirms
  it.
  [ADR-0391](ADR-0391-every-native-host-drives-the-scene-frame.md) for §4's `DevSceneHook` column
  and its sentence on a desktop scene plugin's own driver only: every native host asks the scene
  hook for each presentation's frame.
  [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  for §1's two-variant `ReloadEvent`, §2's rule that a reported reload is always a reassemble and
  the sentences of §1 and §7 that a restart event arrives with a code patcher only: the hook
  reports the version loaded, and the loop derives a reassemble or a restart from its own record.
  [ADR-0394](ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md) for §7's
  exit only: images replace the worker path, which ADR-0394 §7 deletes, and the scene plugin
  stays; no code patcher arrives.
- **Related:** [ADR-0094](ADR-0094-hot-reload-through-subsecond.md) (the rejected Subsecond
  record this one takes the seam from); [ADR-0108](ADR-0108-plugin-scene-render-callback-safety.md)
  (the scene callback's lifetime contract); [ADR-0111](ADR-0111-worker-image-lifetime.md) (admitted
  images stay mapped); [ADR-0088](ADR-0088-official-packages-sdk-and-facade.md) (official packages
  build on `flui-sdk`; its `hooks` module and surface ceiling);
  [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md) (the exceptions this record is the exit
  of, and the reach facts); [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md) (the
  runtime names no host or tool); [ADR-0266](ADR-0266-one-owner-thread-ui-runtimes-isolate.md)
  (owner-local state; §5, a thread per runtime later);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (containment of
  user code); [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md) §3 (the `Send` positions of the
  public API); [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md) §1 (`InputTapFactory`,
  a factory called once per runtime); [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) §7
  (the development agent's hooks, which the loop owns the same way); [ADR-0097](ADR-0097-no-process-global-state-gate.md) (the `globals`
  entries); [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §10 (the lent plugin scene is rendered inline)
- **Revised:** 2026-11-23 — §1, §2, §5 and §7 point to ADR-0393 §3 for the event a hook reports,
  the record a loop keeps and the hook's restart and outcome methods, in place of the two-variant
  `ReloadEvent`, the epoch and the restart event left to a code patcher. 2026-12-23, §4: an
  application with a scene hook draws its windows on the owner thread on every host (ADR-0391 §2).
  2026-12-29, §2, §3: the factories have no `Send` or `Sync` bound, since `AppConfig` stays on the
  owner thread, and the scene hook's builder is `dev_scene`, the bare name ADR-0325 asks for.
- **Sources:** `DioxusLabs/dioxus@cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a`
  (tag `v0.8.0-alpha.3`)
  [packages/cli/src/build/patch.rs:1036-1046](https://github.com/DioxusLabs/dioxus/blob/cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a/packages/cli/src/build/patch.rs#L1036-L1046)
  and [:1107](https://github.com/DioxusLabs/dioxus/blob/cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a/packages/cli/src/build/patch.rs#L1107)

## Context and problem statement

Hot reload reaches a running application through a seam in `flui-view` that names no reload tool.
It was built ahead of the code patcher ADR-0094 proposed, whose spike failed on Windows; ADR-0094
is rejected, so the seam had no accepted record. What `main` held:

| Fact | Evidence |
|---|---|
| `DevReloadHook: Send + 'static` has `attach`, `detach`, `poll` and an unsafe `scene_frame`; `ReloadEvent` is `Unchanged` or `Patched`; `ReloadWake` is the hook's `Send + Sync` frame request | `crates/flui-view/src/dev_reload.rs` |
| The application installs one instance, `AppConfig::dev_reload(impl DevReloadHook)`, and every clone of the configuration shares it | `crates/flui-app/src/app/config.rs` |
| The `Send` bound is there only because the instance travels inside `AppConfig`, which is `Send`; every call is on the owner thread | the trait's docs; `crates/flui-app/src/app/hot_reload.rs` |
| The host keeps the instance in `Arc<Mutex<Slot>>`, lends it out of the slot for each call and catches each call's panic by hand | `crates/flui-app/src/app/hot_reload.rs` (`DevReload`, `lend`, `disable`) |
| Hosts called different methods when this record was accepted: desktop and iOS `attach`, `poll` and `detach`; Android only `scene_frame`; the web none. A worker hook did nothing on Android, a scene hook nothing elsewhere ([ADR-0391](ADR-0391-every-native-host-drives-the-scene-frame.md) has every native host ask the scene hook) | the trait's module table; `runner/desktop.rs`, `runner/ios.rs`, `runner/main_window.rs`, `runner/android.rs` |
| `flui-app` has no edge to `flui-hot-reload` under any feature | `FACTS` in `tools/xtask/src/workspace/reach.rs` |
| `flui-hot-reload` is an official package (`tier-kind = "official"`), implementing both hooks behind its `host-hook` feature | `crates/flui-hot-reload/Cargo.toml`, `src/hook.rs` |
| Nine manifest exceptions are debt of the dlopen path: in `flui-hot-reload` two `reach-exceptions` and six `globals`; in `flui-view` one `globals` (`REGISTRY_STACK`, `ManuallyDrop` for a hot-reload `cdylib`) | the manifests' `[package.metadata.flui]` |

What is the contract of the reload seam, independent of the tool behind it, and where do the dlopen
path's exceptions exit?

## Decision drivers

- The host names no reload tool and the tool names no host (ADR-0083, ADR-0088 §2).
- State only the owner thread touches is owner-local: `Send` on a value that never leaves the
  thread, and `Arc<Mutex<_>>` around it, are the "Not" column of AGENTS.md's "Current forms"
  (ADR-0266).
- A hook has one set of calls: a host that accepts it calls all of it, so its author knows what runs
  on every platform it is installed on.
- A hook is user code: a panic, a re-entry or a missing hook costs hot reload, never the frame
  (ADR-0287, ADR-0281).
- Several owner threads may come later (ADR-0266 §5), and one instance cannot be split
  between them.
- An exception names the change that removes it (ADR-0081 §2, ADR-0097).
- CI executes Linux and wasm32 only, and what a code patcher needs is upstream and on devices.

## Considered options

1. Keep the built shape: one `Send` instance in `AppConfig`, with `scene_frame` on the same trait.
2. A factory in `AppConfig`, a `'static` hook built on each loop's owner thread, and the scene frame
   in a hook of its own.
3. Delete the dlopen path, its exceptions and the seam, and run without hot reload until a code
   patcher arrives.
4. Leave the seam without a record until a code patcher (ADR-0094) is ready, and settle it then.

## Decision

Chosen option: 2, because the seam is independent of the tool and is already held by tests, and
the factory turns "called only on the owner thread" from a promise in the docs into a fact the
compiler checks.

§1. **The reload hook is `'static`, not `Send`.** In `flui_view::dev_reload`, which a package reaches
as `flui_sdk::view::dev_reload`:

```rust
pub trait DevReloadHook: 'static {
    /// Once per event loop, on its owner thread, before the first window.
    fn attach(&mut self, wake: ReloadWake);
    /// The loop is ending. Every `attach` is paired with one `detach`.
    fn detach(&mut self) {}
    /// At each UI runtime's frame boundary: what changed since the last poll.
    fn poll(&mut self) -> ReloadEvent;
}

// `ReloadEvent`, the `CodeVersion` it carries and the hook's `run_entry` and `applied`: ADR-0393 §3.

/// The one value that crosses threads: a hook's watcher asks for a frame through it.
#[derive(Clone)]
pub struct ReloadWake(Arc<dyn Fn() + Send + Sync>);
```

Without `Send` the compiler keeps the instance on the thread that built it, and a hook keeps its
state in `Rc`, `Cell` and `RefCell` instead of locks and atomics. `ReloadWake` stays `Send + Sync`
because a watcher thread calls it; calling it after its loop has ended does nothing. The trait has
no per-call seam (`call(entry, data)`): it belongs to a code patcher and arrives with its record
(§7). The event a hook reports, and what a loop does with it, are ADR-0393 §3.

§2. **The application installs a factory; each event loop builds its own instance on its owner
thread.**

```rust
impl AppConfig {
    pub fn dev_reload<H: DevReloadHook>(
        self,
        make: impl Fn() -> H + 'static,
    ) -> Self;
}
```

- `AppConfig` holds the factory erased, behind an `Rc`. The configuration
  stays on the owner thread, which its `Rc` fields state, so neither the factory nor the hook has a
  `Send` or `Sync` position (ADR-0323 §1). Its clones share the factory, not an instance. A later call
  replaces the factory.
- An event loop that drives the hook (§4) calls the factory once when it starts, on its owner
  thread, before its first window, and attaches the instance. The loop's owner-local state owns the
  instance and its bookkeeping (`Rc`, `Cell`, `RefCell`; no `static`, no lock). Every UI runtime
  the loop drives is polled through the loop's instance, whatever configuration its window was
  opened with, as the development agent's hooks are handed every window (ADR-0288 §7); opening a
  window never calls the factory. Another loop calls the factory for an instance of its own, so no
  instance is ever attached twice.
- The loop polls the instance at each UI runtime's frame boundary, before the frame's work, and
  keeps beside the instance the record ADR-0393 §3 describes. Each UI runtime, keyed by its
  `UiRuntimeId`, reassembles once when its own boundary finds it behind the version loaded. A UI
  runtime is recorded at that version when its root mounts, so one mounted before a reload applies
  it at its first frame and one mounted after does not replay it; an idle window applies a reload
  when it next draws. A version whose layout differs restarts the loop instead (ADR-0393 §4).
- When the loop ends it detaches the instance and destroys it. A `detach` that arrives while a call
  has the instance lent runs when that call returns.
- A development launcher (ADR-0394 §1) has no configuration until the first image's entry hands one
  over, and the hook that ran that entry holds the image. The launcher gives that instance to its one
  loop, in place of a factory's.
- With no factory installed nothing is built, and the frame boundary costs one `Option` check.

§3. **A scene frame is a hook of its own.**

```rust
pub trait DevSceneHook: 'static {
    /// Draw this frame from a loaded scene plugin instead of the widget tree. `true` means the
    /// host skips the widget pipeline for this frame.
    ///
    /// # Safety
    ///
    /// `render` retains no scene payload, layer clone or annotation whose code or storage belongs
    /// to the plugin image beyond this call, including when it unwinds (ADR-0108).
    unsafe fn scene_frame(
        &mut self,
        width: f64,
        height: f64,
        render: &mut dyn FnMut(&Scene, bool) -> bool,
    ) -> bool;
}

impl AppConfig {
    pub fn dev_scene<H: DevSceneHook>(
        self,
        make: impl Fn() -> H + 'static,
    ) -> Self;
}
```

The method is required: a scene hook that draws nothing has no reason to be installed. The factory
and the instance follow §2: built once per loop on its owner thread, owned by the loop, destroyed
when it ends. The host calls `scene_frame` at the start of every frame on the owner thread, before
the widget pipeline. The callback's second argument is ADR-0108's font namespace reset, and the
lent scene is rendered inline (ADR-0305 §10).

§4. **A host drives every method of each hook it accepts.**

| Host | `DevReloadHook` | `DevSceneHook` |
|---|---|---|
| Windows, macOS, Linux | `attach`, `poll` at each boundary, `detach` | `scene_frame` every presentation's frame ([ADR-0391](ADR-0391-every-native-host-drives-the-scene-frame.md)) |
| iOS | `attach`, `poll` at each boundary, `detach` | `scene_frame` every presentation's frame ([ADR-0391](ADR-0391-every-native-host-drives-the-scene-frame.md)) |
| Android | not driven | `scene_frame` every frame |
| Web | not driven | not driven |

A host that does not drive an installed hook never calls its factory and logs once, when its loop
starts, that the hook is not driven there. Every native host asks the scene hook for each
presentation's frame through one seam in `flui-app`, and an application with a scene hook draws its
windows on the owner thread on every host
([ADR-0391](ADR-0391-every-native-host-drives-the-scene-frame.md) §1, §2).
Widget reload on Android and the web is a shortfall in `docs/gaps.md`, not part of this contract.

§5. **A hook's failure costs hot reload, never the frame.** The factory and every hook method are
user code:

- **Lend.** The loop takes the instance out of its slot and commits the slot's bookkeeping before
  the call, so no borrow of the slot is held while the hook runs (ADR-0287 §1). A call that
  re-enters the host, such as a `wake` whose redraw pumps a frame synchronously, finds the slot
  empty: the nested call's outcome is a typed "absent", and it is skipped (ADR-0266), never a
  deadlock or a `BUG:` panic.
- **Panic.** Each call runs inside `FirstPanic::contain`. A panic retires the hook for the rest of
  the loop: its payload goes to `discard_payload`, because nobody resumes a development tool's
  failure into the frame; the `tracing::error!` that reports it runs after the instance is out of
  the slot, contained, since a subscriber is user code; the instance is destroyed with
  `drop_contained`, since its `Drop` may panic too (ADR-0281 §2, §3). The frame that caught the panic
  continues and the UI runtime is untouched.
- **Each point.** The same holds for the factory (the loop runs without that hook), `attach` (the
  hook is retired without a `detach`), `poll`, `detach`, `scene_frame` and the destruction when the
  loop ends. A later loop calls the factory again. A `scene_frame` whose render panics or returns
  `false` keeps the font reset pending (ADR-0108). `run_entry` is the one call whose panic keeps
  the hook: it is the application's entry panicking, and it fails that restart (ADR-0393 §3).
- A destructor that panics while the thread is already unwinding aborts, as in std (ADR-0281 §1);
  nothing guards it.

§6. **The reload tool is an official package on `flui-sdk` alone.**

- `flui-hot-reload` is an official package. Its normal dependencies are `flui-sdk` and the contract
  crates (ADR-0088 §2), with no `edge-exceptions`, and it implements §1 and §3 through
  `flui_sdk::view::dev_reload`.
- The items of the plugin ABI that its `app-plugin` half names are Evolving items of
  `flui_sdk::hooks`, which ADR-0088 §4 keeps outside its surface ceiling, each pinned in
  `crates/flui-sdk/tests/surface.rs`: `PluginPipeline` (the root a plugin image mounts, its
  binding, pipeline owner and layer tree behind one frame call) and its `PluginFrameError`,
  `Scene` and `LayerTree`, and `TextContextHandle`. The binding, `PipelineCell` and
  `PipelineOwner` stay behind `PluginPipeline`, and `flui_view::__runtime` stays out of the SDK,
  as `crates/flui-view/ARCHITECTURE.md` requires. These items stay while the scene plugin does (§7).
- No core crate, no host and not the facade names the package in any form: `flui-app`,
  `flui-runtime` and `flui` have no edge to it, and the facade has no reload feature, by the rule
  that the facade names no official package (ADR-0088 §6). An application adds the package as a
  direct dependency, or runs under the development launcher `flui run` builds, which names it
  (ADR-0394 §1); no `flui create` template names it, and a release build carries no loader or
  watcher.
- The package reaches the application only through the hooks of §1 and §3.

§7. **The dlopen path is the package's implementation, and ADR-0394 is its exit.**

- The `--scene` plugin and `app_plugin!`, ADR-0394's images and their loader are how the package
  implements the hooks. The framework states no rule about them; ADR-0108 and ADR-0111 hold their
  lifetime contracts.
- What the path keeps in the framework is debt: `flui-view`'s `REGISTRY_STACK` in `ManuallyDrop`
  form; the three statics `app_plugin!` emits; its `reach-exceptions` for `windows` and
  `android_log-sys`, which the loader needs and which stay with it, since ADR-0394's images load
  through it too.
- ADR-0394 §7 deleted the worker path: the worker template, the worker driver and hook,
  `hot_reload_worker!`, the `hot_reload_counter` example, the `dispatch::REQUEST_REBUILD` and
  `worker::WORKER_BUILDS` statics and `flui run`'s host/worker projects. The scene plugin stayed,
  with `app_plugin!`, the `hot_reload_lifecycle_fixture` example that loads it and the entries
  above it needs.
- A code patcher would arrive as its own `Proposed` record, with the per-call seam it needs;
  ADR-0394 needs none.

### Consequences

- Good, because "called only on the owner thread" is a type fact: an instance cannot leave the
  thread that built it, and a hook keeps owner-local state without locks.
- Good, because each hook has one set of calls on every host that accepts it, so a polled hook no
  longer sits silently on Android and a scene hook no longer sits silently on the desktop.
- Good, because the fifteen exceptions name an accepted record with a stated exit.
- Good, because a second owner thread gets an instance of its own from the same configuration.
- Bad, because `dev_reload` breaks its callers: they pass a closure that builds the hook, and
  the Android `--scene` host moves to `dev_scene`.
- Bad, because a reload that kept `State` needed a three-crate project until ADR-0394,
  and Android and the web have no widget reload.
- Neutral, because the reload tiers are ADR-0393's, which a hook reports as versions.

### Confirmation

- **The compiler.** Both hooks are `'static` alone. The doctests of `AppConfig::dev_reload` and
  `AppConfig::dev_scene` each install a hook that holds an `Rc`, and compile only without `Send`.
  `tests/ui/scene_frame_is_unsafe.rs` refuses a safe `scene_frame` call (E0133).
- **`cargo xtask reach`.** The facts `flui-hot-reload must be absent from flui-app's default graph`
  and `flui-hot-reload must be absent from flui-app's graph with every feature` hold §6 for the
  host, and `flui-hot-reload must be absent from the facade's graph with every feature` holds it
  for the facade.
- **`cargo xtask workspace`.** It refuses `edge-exceptions` under `packages/`, so the package's move
  there proves "on `flui-sdk` alone". `cargo xtask globals` and `cargo xtask reach` read §7's entries,
  each with `exit = "ADR-0311"`, and report each as stale once nothing it names remains.
- **Tests that exist.** The host's `app::hot_reload::tests` (`crates/flui-app/src/app/hot_reload/tests.rs`):
  `a_version_polled_through_the_hook_reassembles_the_ui_runtime`,
  `without_a_hook_the_frame_is_unchanged`, `one_version_reaches_every_ui_runtime_exactly_once`,
  `a_ui_runtime_mounted_after_a_version_does_not_replay_it`,
  `a_ui_runtime_mounted_before_a_version_applies_it_at_its_first_boundary`,
  `a_panicking_poll_disables_the_hook_and_the_frame_continues`,
  `a_detach_that_arrives_during_a_hook_call_runs_when_the_call_returns`,
  `a_panicking_attach_leaves_the_loop_without_reload` (ADR-0393 §3 replaced
  `each_reload_event_maps_to_the_ui_runtime_tier` with the record's tests); the runner's
  `main_window_reload_hook_stays_attached_across_failed_reopens_and_detaches_with_loop`. The
  package's (`crates/flui-hot-reload/src/hook/tests.rs`):
  `an_artifact_change_wakes_the_host`, `dropping_a_watcher_joins_its_thread`,
  `scene_frame_without_a_loaded_plugin_draws_nothing` and `scene_frame_reset_recovery_matrix`.
  `flui-view`'s `a_wake_clone_calls_the_same_host_request`.
- **The scene hook's.** `dev_scene` (`crates/flui-app/tests/dev_scene.rs`):
  `each_loop_builds_a_hook_of_its_own_and_destroys_it`,
  `a_factory_that_panics_leaves_the_window_its_widgets` and
  `a_hook_that_panics_is_dropped_and_the_frame_shows_the_widgets`; the lend's
  `a_call_inside_a_hooks_own_call_finds_no_hook`.
- **The reload hook's factory.** `dev_reload` (`crates/flui-app/tests/dev_reload.rs`):
  `each_loop_builds_a_hook_of_its_own_for_every_window`,
  `a_factory_that_panics_leaves_its_loop_without_reload` and
  `a_restart_never_calls_the_later_applications_factory`; the matrix's
  `each_loop_attaches_and_detaches_a_hook_of_its_own`,
  `a_hook_that_panics_as_its_loop_ends_is_destroyed_with_it` and
  `a_poll_that_panics_after_its_loop_ended_gets_no_detach`. That Android and the web never call the
  factory is read for: their runners name it only in `log_undriven_hooks`.

## Pros and cons of the options

### 1. Keep the built shape

- Good, because nothing changes and the tests already pass.
- Bad, because `Send` stays on a value that never leaves the owner thread, and the host keeps it
  behind `Arc<Mutex<_>>`, both in the "Not" column.
- Bad, because one trait holds two roles that a host may not call together: a polled hook does
  nothing on Android, and the trait's docs carry the table that says which host calls which.
- Bad, because one instance cannot serve two owner threads.

### 2. A factory, an owner-thread hook and a scene hook of its own (chosen)

- Good, because the compiler holds the owner-thread rule, and owner-local state replaces the lock.
- Good, because each hook's calls are the same on every host that drives it.
- Good, because the shape is `InputTapFactory`'s, without its thread bounds.
- Bad, because it breaks `dev_reload`'s callers.

### 3. Delete the dlopen path and run without hot reload

- Good, because it is the cleanest: the fifteen exceptions, the `ManuallyDrop` registry stack and
  the plugin ABI leave at once.
- Bad, because it takes away a feature that works (a logic edit reloads with `State` kept, on
  desktop and iOS) for as long as the code patcher's condition lies upstream.
- Neutral, because it is reversible, as option 2 is.

### 4. Wait for a code patcher

- Good, because the seam would be settled once, with the per-call routing a patcher needs.
- Bad, because fifteen exceptions keep naming a record that is not a rule, with no date or condition
  under the project's control, and the seam the tests hold stays undecided.

## More information

- **Subsecond's condition.** The spike (ADR-0094, "What the spike showed") failed on Windows x64
  because `dx`'s missing-symbol stub is `movabs rax, imm64; jmp rax`, and RAX carries `__chkstk`'s
  argument. The stub is unchanged at `DioxusLabs/dioxus@cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a`
  (tag `v0.8.0-alpha.3`)
  [packages/cli/src/build/patch.rs:1036-1046](https://github.com/DioxusLabs/dioxus/blob/cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a/packages/cli/src/build/patch.rs#L1036-L1046);
  the non-Windows x86-64 branch
  of the same function already uses `jmp [rip+0]` followed by the address (`:1107`), which is the
  one-line fix. Subsecond returns when a `dx` release keeps RAX on Windows x64, not on a date: then
  it comes back as a `Proposed` record, and its spike runs first on Linux, where CI's container can
  run it, then on Windows, macOS and Android devices.
- **Revisit** this record when ADR-0266 §5 brings a thread per runtime: the factory may then be
  called per runtime instead of per loop.
- A factory of the same purpose: `flui_runtime::InputTapFactory` (`crates/flui-runtime/src/input_tap.rs`).
