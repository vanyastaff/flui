# ADR-0082: `flui-platform` is the contract crate; OS backends stay in `flui-native`

- **Status:** Accepted (2026-09-26)
- **Date:** 2026-09-25
- **Revised:** 2026-11-18 — §2 no longer names `Task`, `BackgroundExecutor` and
  `prompt_for_paths` as what a Stable `Platform` would carry: they are gone (ADR-0151 §9,
  ADR-0327 §3).
- **Superseded-by:** [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) for §1 (what the
  contract crate holds), §2 (the crates' names and what the core host keeps) and §5's Linux row
  (winit as the Linux host), and for §4 step 2 jointly with
  [ADR-0254](ADR-0254-window-contract.md) (callbacks lose `Send`); ADR-0254 alone for the other
  step of §4 (the registrations become handler methods) and for the raw-handle impls on
  `dyn PlatformWindow` and `dyn HostWindow` in §3;
  [ADR-0419](ADR-0419-a-com-object-of-the-win32-host-is-send-and-sync-and-keeps-owner-state-in-a-slot-of-its-thread.md)
  for one clause of §4 step 2 only ("and `OwnerSlot` is deleted"). The remaining sections are
  unchanged.
  Also [ADR-0327](ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md) for §4 only (an owner-only callback is kept sound by the compiler, not by `OwnerSlot`'s refusal).
  Also [ADR-0375](ADR-0375-before-the-first-release-a-pull-request-runs-a-fixed-gate-and-no-api-contract-gate.md)
  for the API-closure gate only (Confirmation): the rule stands and its reader confirms it.
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  for the `xtask workspace` and `xtask reach` gates only (§3, Verification): the rule stands and
  its reader confirms it.
- **Amended by:** [ADR-0213](ADR-0213-input-capabilities.md) (§5: `PlatformCapabilities` is
  replaced by handle-derived availability and `InputCapabilities`)
- **Amends:** [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) §2,
  [ADR-0031](ADR-0031-platform-haptics-capability-and-system-chrome-deferral.md) §1–§3,
  [ADR-0038](ADR-0038-data-transfer-architecture.md) §4 and §9, and
  [ADR-0039](ADR-0039-event-loop-affinity-capability.md) §1–§2 (where the traits live; the
  `Send` bound on registered callbacks and the deletion of `capabilities` are §4's and §5's, which
  are Proposed); [ADR-0037](ADR-0037-presentation-ownership-domains.md)
  (the `interaction -> platform` edge becomes `interaction -> platform-api`)
- **Related:** [ADR-0035](ADR-0035-lifecycle-consolidation-and-frames-enabled.md),
  [ADR-0047](ADR-0047-unified-execution-services.md),
  [ADR-0063](ADR-0063-the-renderer-owns-its-surface-target.md),
  [ADR-0071](ADR-0071-macos-binds-appkit-through-objc2.md),
  [ADR-0072](ADR-0072-presentation-native-execution.md),
  [ADR-0073](ADR-0073-uikit-scene-ownership.md),
  [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md),
  [ADR-0084](ADR-0084-open-capability-seam-and-plugins.md),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md),
  [ADR-0090](ADR-0090-ime-pull-text-store-contract.md)
- **Refs:** decision D1 of the
  [architecture review](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-09-25-architecture-review/report-architecture.ru.md);
  index in [`design/decisions.md`](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/design/decisions.md)

> **Sections not yet accepted:** §4 and the part of §5 other than the retirement of `PlatformEmbedder`, `BasicVelocityTracker`, `TimestampProvider` and `SystemTimestamp`.

## Context

`flui-native` holds two different things in one crate: the contracts the framework programs
against (`PlatformWindow`, `PlatformTextInput`, `PlatformHaptics`, `Clipboard`, the input
vocabulary) and every OS backend that implements them (`src/platforms/` has `windows`, `macos`,
`linux`, `winit`, `android`, `ios`, `web` and `headless`). Anything that names a contract links
all of it.

One import does exactly that below the host tier. `flui-interaction` depends on `flui-native`
(`crates/flui-interaction/Cargo.toml:31`) for `use flui_native::traits::PlatformTextInput;`
(`crates/flui-interaction/src/text_input/mod.rs:27`), its only `flui_native` import. The widget
harness adds a second edge under its `testing` feature (`crates/flui-widgets/Cargo.toml:94`),
for a fake text input (`crates/flui-widgets/src/testing/harness.rs:157,170`). Because
`flui-native`'s default feature is `desktop = ["dep:winit"]`
(`crates/flui-native/Cargo.toml:300,303`), winit and the `windows` crate are in the normal
graph of `flui-interaction`, `flui-view` and everything above them: on this host
`cargo tree -p flui-interaction -e normal -i winit --locked` prints
`winit <- flui-native <- flui-interaction`. Headless and wasm cleanliness of the UI stack is
therefore an accident, a plugin that wants one capability trait would link every backend, and
an edit to the Win32 backend rebuilds the UI stack.

The contracts themselves carry backend and threading assumptions that a contract crate cannot
keep:

- `Platform: Send + Sync + 'static` (`crates/flui-native/src/traits/platform.rs:92`) and
  `PlatformWindow: Send + Sync` (`crates/flui-native/src/traits/window.rs:80` when this was
  written) register callbacks as `Box<dyn FnMut(..) + Send>`: `set_exit_policy_hook`,
  `set_wake_deadline_hook`, `on_keyboard_layout_change`, `on_quit`, `on_reopen`,
  `on_window_event`, `on_open_urls` (`platform.rs:158,219,359-386`) and the window's `on_input`,
  `on_request_frame`, `on_resize`, `on_close` and the rest (`window.rs:392-570`; this and the
  next two `window.rs` citations are to `crates/flui-native/src/traits/window.rs` as it was
  before §3's second change removed it). `OwnerPlatform::on_wake` and `SharedPlatform`'s
  forwarding registrations (`traits/owner.rs:95,258-307`) carry the same bound. Delivery is on
  the owner thread by construction (ADR-0039 §2), so the bound only forces callers to be `Send`.
  The runner's own comment names the consequence: "the platform callback surface still requires
  `Send`, so the `!Send` UI runtime this holds remains in owner TLS"
  (`crates/flui-app/src/app/runner/host.rs:32-34`).
- `PlatformWindow` names winit under a feature (`fn as_winit(&self) -> Option<&Arc<Window>>`,
  `window.rs:679-683`) and returns `PlatformAccessibility`, which speaks AccessKit
  (`window.rs:263-265`).
- A second, older window family (`Window`, `WindowManager`, `WindowBuilder`, a crate-local
  `RawWindowHandle` enum, in a module since removed by ADR-0237) exposes
  `fn raw_window_handle(&self) -> RawWindowHandle` (`window.rs:196`). Nothing outside the crate
  uses it; neither `PlatformEmbedder` (retired by the adopted §5 subset), `PlatformCapabilities`
  (then in `traits/capabilities.rs`, returned by `Platform::capabilities`; removed by ADR-0213),
  `BasicVelocityTracker` (also retired) nor `LinuxPlatform`
  (`src/platforms/linux/mod.rs:108`) has a user outside the crate (`grep -rln` over `crates`,
  `src`, `examples`, `tools`). `LinuxPlatform::new` is an `unimplemented!` stub
  (`linux/mod.rs:120-124`); Linux runs on the winit backend, which `flui-app` enables per target
  (`crates/flui-app/Cargo.toml:159`).
- More than one backend can serve an OS: `winit-backend` is "optional on Windows/macOS"
  (`crates/flui-native/src/platforms/mod.rs:28-32`), so a Windows build can select a backend
  CI never exercises there.
- `flui-native` starts its own tokio runtime (`crates/flui-native/src/executor.rs:60-70`),
  which ADR-0047 marked for removal along with `Task` and `BackgroundExecutor`.

## Decision

### 1. A new crate, `flui-platform`, holds the contracts

`flui-platform` is tier C, kind `stable` (ADR-0081). It contains what the framework, plugins
and tests program against, and nothing that names an OS, winit, AccessKit or tokio:

- the per-window contract `PlatformWindow`, without `as_winit` and without `accessibility()`;
- the capability traits `PlatformTextInput`, `PlatformHaptics` and `DragTransport` with its
  vocabulary (`DataTransferOffer`), and the plain-text clipboard read (ADR-0312 §6); display
  vocabulary is `DisplaySnapshot` and its types, which replaced `PlatformDisplay` (ADR-0236);
- the input and window vocabulary: `PlatformInput`, `DispatchEventResult`, `DragDropEvent`,
  `WindowEvent`, `WindowId`, `WindowOptions`, `WindowMode`, `WindowAppearance`, `WindowBounds`,
  `WindowExecutionState` (the single lifecycle state machine of ADR-0035), `CursorError`, and the
  error types those signatures return;
- the capability seam of ADR-0084 (`PlatformCapability`, `CapabilityProvider`, `Unsupported`).

Its public signatures follow ADR-0089: `raw-window-handle` 0.6 only through
`HasWindowHandle`/`HasDisplayHandle`/`HandleError`, `cursor-icon` and `serde` as allowed 1.x
dependencies, and no `ui-events`, `keyboard-types`, `dpi` or `accesskit` type. Where today's
vocabulary re-exports one of those, the own type is introduced before the crate's first
release, not in the move.

### 2. `flui-native` keeps the backends and the host-facing surface

`flui-native` becomes tier H, kind `internal`. It keeps every OS backend, the host-facing
`Platform` trait, `OwnerPlatform`, `PlatformProxy`, `PendingWindow`/`WindowOpen`,
the prompt APIs, and, until the amendment below, `PlatformAccessibility` (its signatures are
AccessKit's). Only composition
roots depend on it: `flui-app`, and tests that drive a backend.

`PlatformAccessibility` has two consumers in `flui-app`, not one: the runner reads the bridge from
`HostWindow::accessibility` when a window opens, and the UI runtime core (`PresentationWindow`, and
`PresentationState`, which wires and withdraws the bridge) holds it. It is the one
`flui_native` name the UI runtime core's production code still uses, so moving the UI runtime core into
`flui-runtime` (ADR-0083) has to amend this section first: either a runtime-owned accessibility
port, typed through `flui_semantics`, that a host adapter implements over
`Arc<dyn PlatformAccessibility>`, or `PlatformAccessibility` itself moved to a crate at tier S
or below that may depend on `accesskit`.

**Amended (2026-09-26): the second option.** `PlatformAccessibility` and its two listener aliases
(`AccessibilityActivationListener`, `AccessibilityActionListener`) move to
`flui_semantics::platform`, next to the AccessKit translation that produces what `publish`
carries (`tree_to_update`, `semantics_action_for`). `flui-semantics` is tier S and already
depends on `accesskit`. `flui-native` depends on `flui-semantics` and re-exports the three names
at `flui_native::traits`, so no backend or host path changes (`flui-native` sits
in tier H over `flui-semantics`' tier S, the same edge [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md)'s
table states today). `HostWindow::accessibility` stays in `flui-native`: only the trait
moved, not the discovery. A runtime-owned port was not chosen because it has one implementation
and would move the translation in `PresentationState` into the host. The trait is still not in
`flui-platform`: [ADR-0084](ADR-0084-open-capability-seam-and-plugins.md) (Proposed) asks
every backend, third-party ones included, to implement it, and an out-of-tree backend would then
depend on the internal `flui-semantics`; that clause has to re-home the trait, or re-export it
through a contract crate, when it is accepted.

`Platform` stays effectively sealed, as ADR-0039 §1 describes: an out-of-crate backend cannot mint
the `OwnerPlatform` its `run()` hands to `on_ready`. This record does not open that minting seam;
it stays with #560. Keeping `Platform` out of the Stable crate keeps the core host's own vocabulary
(its `NativeExecutor`, ADR-0327 §3) out of the Stable surface; the file prompts and `Task` have
left `Platform` altogether (ADR-0151 §9).

### 3. Move the contracts in two changes, re-exporting them

**First change (accepted).** Every item §1 lists except `PlatformWindow` and the ADR-0084 seam
moves to `flui-platform` with its signature unchanged: `PlatformTextInput`,
`PlatformHaptics`, `PlatformDisplay`/`DisplayId` (since replaced by `DisplaySnapshot`, ADR-0236), `Clipboard`/`ClipboardItem`, the whole
`data_transfer` module, the input vocabulary (`PlatformInput`, `DispatchEventResult`,
`DragDropEvent`, the re-exported `ui-events` pointer and keyboard types, the pixel conversion
helpers) and the window vocabulary (`WindowId` with its inherent impl, `WindowOptions`,
`WindowReveal`, `WindowMode`, `WindowEvent`, `WindowExecutionState`, `WindowShowError`,
`WindowAppearance` (since replaced by `Brightness`, ADR-0349), `WindowBackgroundAppearance` (since replaced by `WindowCommand::SetMaterial`,
ADR-0254 §3), `WindowBounds`, `CursorError`).
`flui-native` re-exports every moved item at its old path, so no caller outside the two
edges changes; `flui-interaction` and the widget harness switch to `flui-platform`.
`BasicVelocityTracker`, `TimestampProvider` and `SystemTimestamp` stay in `flui-native` until
§5 deletes them.

`PlatformWindow` waits because moving it changes no reach: no crate below `flui-app` names it.
Its move is not mechanical either: taking `accessibility()` off the trait needs a host-side
subtrait returned by `Platform::open_window`, `WindowOpen::Ready` and `PendingWindow`, touching
about fifty `dyn PlatformWindow` sites in `flui-app` across four backends, two of which CI only
type-checks.

**Second change (accepted on merge, verification pending).** `PlatformWindow` moves without `as_winit` (nothing calls it) and
without `accessibility()`, which becomes a method of a backend-side extension trait in
`flui-native` that the runner uses: `HostWindow: PlatformWindow`. `Platform::open_window`,
`WindowOpen::Ready`/`try_ready` and `PendingWindow` return the window as a `dyn HostWindow`,
which upcasts to `dyn PlatformWindow` (an owner-local `Rc` since ADR-0254 §5, whose
`surface_target()` is the renderer target; the window no longer repeats the raw-handle impls).
The runner reads the bridge once, when it turns an
open result into a UI runtime, and hands the UI runtime the window with its bridge beside it; production
code has no implicit conversion from a bare window, so dropping the bridge takes an explicit
`None` rather than a `.into()`. The
contract crate gains `cursor-icon` (re-exported as `CursorIcon`) and `raw-window-handle`, both
allowed by ADR-0089, and its manifest adds `reach-forbid = ["accesskit", "tokio"]`.

Acceptance of the first change, until `cargo xtask reach` (ADR-0081 §2) exists to state it as
a reach fact:

- `flui-native`'s manifest lists `allowed-dependents = ["flui-app"]`, and
  `cargo xtask workspace` reports no finding (it reported
  `flui-interaction depends on flui-native` and `flui-widgets depends on flui-native` before
  the change). Layers already forbid an upward edge to `flui-app` and any edge to an example or
  tool, so this direct-edge rule means nothing layered below `flui-app` reaches `flui-native`
  through a chain of workspace crates.
- `cargo tree --locked --target all -e normal` for `flui-interaction`,
  `flui-widgets --features testing` and `flui-platform` names none of `flui-native`,
  `winit`, `windows`, `objc2-app-kit`, `android-activity`, `ndk` or `tokio`. That is a grep over
  the full tree rather than a `cargo tree -i` probe, because `-i` errors on an absent package
  instead of printing nothing.

The contract crate sits in tier C (`flui-platform`, order 1).

### 4. Second change: registered callbacks lose `Send`, one backend at a time

Every callback registered through `Platform` or `PlatformWindow` is delivered on the owner
thread, so the contract states that and drops the bound: `Box<dyn FnMut(..)>` instead of
`Box<dyn FnMut(..) + Send>`. The traits themselves stayed `Send + Sync` here;
ADR-0254 §5 later
made the window owner-local, and what reaches the raster thread is the `Send + Sync` surface
target it hands out (ADR-0063).

A trait signature cannot differ per backend, so the order is:

1. each backend moves its callback storage to owner-thread-only state and **refuses a
   registration made from any other thread**, dropping the refused callback on the thread that
   registered it. The public signatures keep `+ Send`; with owner-only storage the adapter is the
   free coercion `Box<dyn F + Send>` to `Box<dyn F>`. Win32, AppKit, winit, UIKit, Android, web
   and headless each do this in a separate change, each with the live-run evidence below.
2. one change drops `+ Send` from the signatures once every backend stores callbacks owner-only
   **and** registration is reachable only through types that prove the owner thread.

While the host is `Send + Sync`, the refusal in step 1 is what keeps step 2 sound; once the host
is owner-local ([ADR-0327](ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md) §1) the compiler keeps it sound and the refusal goes. `Platform` and `PlatformWindow`
are `Send + Sync` and their registrations take `&self`, so without it any thread
could hand over a closure that captures an `Rc` and have it run on the owner while the `Rc`'s
other handle stays on the registering thread. Step 2 therefore also moves registration behind
owner-proof types: the platform hooks (`on_quit`, `on_window_event`, …) onto
`OwnerPlatform`, and window callbacks through an owner-minted `!Send` registrar — for example
`OwnerPlatform::window(&self, &Arc<dyn PlatformWindow>) -> OwnerWindow<'_>`, which fits the
host-side window subtrait of §3's second change.

The headless backend is converted before Win32 drops the bound. `current_platform()` returns
`HeadlessPlatform` on any target when `FLUI_HEADLESS` is set to anything but empty or `0`, so a Windows build runs both
backends behind one signature, and a bound that depends on the target (wgpu's `WasmNotSend`
pattern) cannot express "`!Send` on Windows" while headless still stores `Send` callbacks.

A backend whose storage cannot be made owner-local keeps a `Send` adapter and blocks step 2; that
is the rollback, per backend. When step 2 lands, the runtime's owner host can hold the `!Send`
UI runtime without reaching it from a `Send` closure, and the thread-local cell narrows to the single
trampoline cell of ADR-0083 and ADR-0097.

**Win32, step 1.** Window callbacks live by value in the window's `WindowContext`, and the
platform-level handlers and the owner-turn callback in the owner message window's
`OwnerControlContext`; both sit behind `GWLP_USERDATA` and are reached and freed on the owner
thread only. Every setter installs through that gate. The loop, the platform and the window are
neither `Send` nor `Sync` (ADR-0327 §5), so a setter, an `open_window` or a teardown can only be
called on the thread that owns them, and none of them keeps a path for another thread. The rules of
the gate are tested in `crates/flui-native/src/owner/hwnd_affinity.rs`, and the callbacks'
re-entry and unwind in `crates/flui-native/tests/handler_reentry.rs` and
`window_callback_unwind.rs`.

**The input callback, every backend, steps 1 and 2 (2026-10-13).** The shared backends (winit,
headless, AppKit, UIKit, Android, web) hold a window's input callback in an `OwnerSlot`
(`shared/owner_slot.rs`): the value lives in its owner thread's table, keyed by the slot, and is
created, run and dropped on that thread only; a registration from another thread is refused and
the callback dropped on the thread that made it, and a slot dropped elsewhere leaves its value to
the owner thread's exit. Win32 keeps it in its `WindowContext` as above. With every backend
owner-only for this callback, `PlatformWindow::on_input` takes `Box<dyn FnMut(PlatformInput) ->
DispatchEventResult>` without `Send` (ADR-0207 §8); the refusal, not a registrar type, is what
keeps that sound while the window is `Send`, and the other `on_*` callbacks keep `+ Send` until their
slots move the same way. Once the window is owner-local (ADR-0327 §1), a callback is reached only
through an `Rc` window, the compiler refuses the off-owner registration, and `OwnerSlot` is deleted.
`an_input_callback_registered_off_the_owner_thread_is_refused` and the `ui_pass` fixture
`input_callback_captures_rc` pin it. Only the headless and Win32 paths ran on the implementing
host; AppKit, UIKit, Android and web are type-checked (UIKit not even that without `clang`).

### 5. One backend per OS

**Adopted in part (2026-10-04): unused helper retirement.** `PlatformEmbedder`
and its private event vocabulary, `BasicVelocityTracker`, `TimestampProvider`
and `SystemTimestamp` are removed. Full source inspection of their modules and
`rg` across `crates`, `packages`, `src` and `examples` found only definitions and
re-exports, with no implementation or production caller. Native input timestamp
sources and the interaction layer's actual velocity tracker remain in place.
The compile-fail example on `flui_native::traits` pins the removed imports as
seen by consumers. The backend selection, capability removal and other deletions
below remain proposed; this adoption does not silently accept the rest of §5.

| Target | Backend |
|---|---|
| Windows | `platforms::windows` |
| macOS | `platforms::macos` (ADR-0071) |
| Linux | `platforms::winit`, until a native Wayland/X11 backend has a second reason to exist |
| Android | `platforms::android` |
| iOS | `platforms::ios` (ADR-0073) |
| wasm32 | `platforms::web` |
| tests | `platforms::headless` |

`winit-backend` stops being selectable on Windows and macOS. Deleted, since nothing outside the
crate uses them: `LinuxPlatform`, the `src/window.rs` family (including `RawWindowHandle` and
`fn raw_window_handle`), `PlatformEmbedder`, `PlatformCapabilities` with
`Platform::capabilities`, `BasicVelocityTracker`, and the `desktop` and `web` features, which
have zero `cfg` sites in `crates/flui-native/src` (ADR-0081 §4). The crate's own tokio runtime
goes with ADR-0047's consolidation, not here.

## Alternatives considered

- **Move the backends into `flui-app`.** The composition root would grow by the whole backend
  code base, with `unsafe` OS glue interleaved with runtime code, and plugins would still have no
  small crate to depend on.
- **One crate per backend** (`flui-native-windows`, …). The backends share `shared/` modules
  and the `OwnerPlatform` minting rule; splitting them now forces that seam open before #560
  designs it, and multiplies release units for no second consumer.
- **Move `Platform` and `OwnerPlatform` into the contract crate too.** It would freeze about
  thirty methods, `Task` and the prompt APIs into a Stable crate, and still not let an external
  backend implement it, because minting stays sealed.
- **Only drop the default `desktop` feature.** It removes winit from the UI graph but leaves the
  `windows` target dependency, the `objc2` stack and every backend's code linked through the one
  import.
- **Make `Platform` itself `!Send`.** ADR-0039 already rejected it: background resolution of the
  clipboard and shell dispatches is legitimately cross-thread.

## Consequences

- `flui-interaction` and `flui-widgets` stop linking OS crates; `cargo xtask reach` can gate it.
  An OS-backend edit no longer rebuilds them: measured on the first change by building
  `flui-widgets --features testing`, touching `crates/flui-native/src/platforms/windows/window.rs`
  and rebuilding with `-v`, which compiled nothing.
- `flui-native` sits in tier H with `flui-app`. Its layer-2 position in ADR-0041's table, and
  ADR-0041's `interaction -> platform` edge note, are obsolete.
- ADR-0030 §2, ADR-0031 §1–§3 and ADR-0038 §4 describe traits that now live in
  `flui-platform`; their contracts are unchanged. ADR-0038 §9's required
  `Platform::clipboard()` stays on `Platform` in `flui-native`. ADR-0039 §2's "registration
  writes a `Send` callback" is replaced by §4 above once step 2 lands.
- Win32, AppKit, UIKit and Android are clippy-only in CI (AGENTS.md). Each backend change in §4
  is unverified unless its PR shows a live run ([`cargo xtask device windows-input`](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs) on Windows, the
  macOS smoke path on AppKit).
- Downstream code that imported the deleted items has none in this workspace; the re-exports at
  old paths are removed in the minor after the first change, with a CHANGELOG note.

## Verification

The first change is held by `flui-native`'s `allowed-dependents` (`cargo xtask workspace`) and
by the `flui_platform` crate doctest, which implements `PlatformTextInput` and
`PlatformHaptics` with no `flui-native` in scope. The second change is held by:

- `cargo xtask reach` (ADR-0081) with `flui-native`, `winit`, `windows`, `objc2-app-kit`,
  `objc2-ui-kit`, `android-activity` and `ndk` forbidden for tier K, and a reach fact for
  `flui-platform` itself: its tier C set forbids the OS crates and winit, and its own
  `reach-forbid` entry (ADR-0081 §2) adds `tokio` and `accesskit`;
- `PlatformWindow`'s doctest implements it with no `flui-native` in scope, and its twin
  `tests/compile_fail/a_window_supplies_no_accessibility_bridge.rs`, identical but for an
  `accessibility` method, is rejected with E0407;
- `flui-native`'s `host_window` tests (a headless `open_window` result keeps its bridge and
  upcasts to the same window; its surface target is a raw-handle source).

A backend change is checked by CI's `cross-typecheck` job for Win32, AppKit, Android and iOS.
For the second change only Win32 and AppKit (`aarch64-apple-darwin`, with `a11y`) and the Linux
`winit-backend` build of `flui-native` with `a11y` were type-checked. Outstanding for it:

- the `cross-typecheck` job's Android and iOS legs (the `android` and `ios` backends, the
  `android.rs`/`ios.rs` runners and `session_controller`), and a wasm32 check of the web
  backend and the `web.rs` runner;
- a recorded live run on Windows ([`cargo xtask device windows-input`](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs)), and a UIA check that a
  real Win32 window still publishes its tree now that its `accessibility` override lives in
  `impl HostWindow`.

Not yet in place:

- A compile-time pin that registered callbacks accept `!Send` closures once step 2 lands: a
  doctest on `PlatformWindow::on_input` that registers a closure capturing an `Rc`.
- The API-closure gate of ADR-0089 run over `flui-platform`, with a planted
  `pub fn f() -> winit::window::WindowId` that it must reject.
