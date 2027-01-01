# ADR-0446: A window is opened through a context capability and closes with its owner

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-14
- **Supersedes:** [ADR-0237](ADR-0237-window-state-and-host-notices.md) §4's last
  three sentences for a window opened through `Windows`, whose guard hands out its handle (a
  shown main window's address still becomes a handle through `flui_app::window_handle`);
  [ADR-0211](ADR-0211-unified-drag-and-drop.md) §4's `WindowPolicy::Shared` sentence;
  [ADR-0266](ADR-0266-one-owner-thread-ui-runtimes-isolate.md) §5's second bullet (a thread per
  runtime as a `WindowPolicy` variant)
- **Related:** [ADR-0091](ADR-0091-one-owner-thread-isolated-realms-raster-thread.md) §3–§5 (the
  windows share one `GpuContext`; its Verification gates this record's step that deletes
  `unstable-windows`), [ADR-0266](ADR-0266-one-owner-thread-ui-runtimes-isolate.md) (a UI runtime
  is a unit of isolation; state shared by windows is an app-scope signal graph, §5),
  [ADR-0078](ADR-0078-rules-live-in-types-and-lints.md) (capabilities come from a
  `LifecycleContext`), [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no ambient state),
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (a capability
  reached from the context and moved into a callback), the close guard of `flui_view::close_guard`
  (a presentation refuses a close while work is unsaved)
- **Sources:** `flutter/flutter@3.50.3` `packages/flutter/lib/src/widgets/_window.dart`;
  `zed-industries/gpui@bcf01c8` `crates/gpui/src/app.rs:1774`, `crates/gpui/src/window.rs:8717`;
  `linebender/xilem@0762143` `xilem/src/window_view.rs:34`, `masonry_winit/src/app_driver.rs:140`;
  Compose Multiplatform,
  [top-level windows management](https://kotlinlang.org/docs/multiplatform/compose-desktop-top-level-windows-management.html);
  SwiftUI `OpenWindowAction`; flutter/flutter#30701 (multi-window tracking issue)

## Context and problem statement

An application opens a window beyond its first with free functions that only the
`unstable-windows` feature publishes. They find the loop through the owner thread's
`APP_RUNTIME` slot, so a call from another thread, before the loop runs or after it quit compiles
and fails at run time, and nothing owns the window they open: it stays until the user closes it or
someone calls `request_presentation_close` with its address. How does a stable application open a
window, who owns it, and how does it learn the window failed to open?

| Fact on `main` | Where |
|:--|:--|
| `open_window(config, policy, root) -> Result<MainWindowReceipt, AppWindowError>` mounts `root` in a new UI runtime with its own renderer; `open_secondary_window(config, policy)` opens a window with no content and no renderer | `crates/flui-app/src/app/runner/secondary_window.rs` |
| Both find the loop through `host::APP_RUNTIME`; a call off the loop is `AppWindowError::NoOwnerLoop` | the same file |
| `open_window` returns before the window exists: native creation can wait for the window's recalled placement, installation waits for the next owner turn, and a renderer, mount or panic failure reaches the caller only through the `MainWindowReceipt` future | `open_window_with_content_impl`, `push_completion`, `MainWindowReceipt` in `application_control.rs` |
| `WindowPolicy::Shared` refuses content (`AppWindowError::UnsupportedPolicy`): a UI runtime draws one presentation | `secondary_window.rs`, the content admission |
| A window's content holds the window open with its close guard; a close the platform lets it refuse becomes a `PendingClose` | `crates/flui-view/src/close_guard.rs` |
| An element reaches its own window through `LifecycleContext::window()`, closes it with `WindowHandle::request_close`, and reaches another window by address with the free functions `window_handle` and `request_presentation_close` | `crates/flui-view/src/window_handle.rs`, `crates/flui-app/src/app/runner/mod.rs` |
| Code with no element runs on the owner thread in the launch callbacks (`on_ready`, `on_open_files`, a later instance's launch) | `crates/flui-app/src/app/application.rs`, `launch.rs` |
| Only desktop hosts open a second window; Android, iOS and the web have one | the `cfg` on both functions |

## Decision drivers

- No ambient state: opening a window is a capability its caller holds, as navigation (ADR-0330)
  and a window's own commands (ADR-0237) are, and a call from the wrong place does not compile
  (ADR-0078).
- One owner for each window, from the call that opens it: a forgotten window is not left on screen
  with nothing to close it, and a window that has not finished opening is owned too.
- Unsaved work survives its owner going: an owner that goes asks the window to close, which its
  close guard may refuse.
- One typed state for an opening window: opening, open, failed with its cause, closed.
- Code with no element (a launch callback, a document the system opens) can open a window.
- One owner thread (ADR-0266): every type is `!Send`, and the state of an opening window is never
  locked.
- No public stub: a policy or variant the code refuses is not published.

## Considered options

1. **Stabilize the free functions** as they are, with `WindowPolicy`.
2. **A capability from the context and the launch callbacks that returns an owning guard.**
3. **A declarative window view only**, as Compose and Xilem have it: a view in the tree opens its
   window while it is mounted and closes it when it leaves.
4. **Windows declared up front by id**, as SwiftUI scenes are: the application lists its window
   kinds in its configuration and opens one by id and value.

## Decision

Chosen option: 2, because it is the only one that holds every driver.

- **Where the types and the rules live.** `flui-view` holds the capability types (`Windows`,
  `OpenWindow`, its state `OpenState`, `OpenError` and the description `NewWindow`) and, beside
  them, the loop's window table (`WindowTable`) with every rule below (the state, the drop, the
  bound, the hand-off to the loop), behind one trait, `WindowHost`, that a host implements to
  create and destroy a native window and mount a root in a new UI runtime. The table and the
  trait are the host seam, reached through `flui-view`'s `__runtime`. The rules are owner-thread
  state that names no host, and `flui-view` is below both hosts, while `flui-testing`'s headless
  host does not depend on `flui-app`. `flui-app`'s runner and `flui-testing`'s headless host each
  implement that trait and nothing more, so the rules exist once.
- **Reaching it.** `LifecycleContext::windows(&self) -> Option<Windows>`; `BuildContext` has no
  such method. The launch callbacks that run on the owner thread with the loop up (`on_ready`,
  `on_open_files`, which a later instance's launch also reaches) receive the same
  `Option<Windows>` beside what they receive today. `None` on a host that opens no second window
  (Android, iOS, the web) and for a bare owner. The headless host opens windows, so
  `flui_testing::scenario::Tester` tests an application's windows.
- **`Windows`** is `Clone` and `!Send`, a weak reference to the loop's window table, as
  `WindowHandle` is to one window. `Windows::open(&self, window: NewWindow, root: impl View) ->
  Result<OpenWindow, OpenError>` admits the open at once: `OpenError::LoopGone` after the loop
  shut down (a desktop quit shuts it down before the widgets are disposed), `OpenError::Quitting`
  while the application quits, `OpenError::TooMany` past the
  table's bound of 64 open windows, so a window whose root opens another does not open without
  end. Each window is isolated (ADR-0266): its own UI runtime, state, `GlobalKey` scope and
  scheduler, and its own renderer slot on the shared `GpuContext` (ADR-0091 §3).
- **`NewWindow`** describes the native window: title, size, its OS options (ADR-0254). The
  runtime settings a window takes today from `AppConfig` (its close-request handler, frame-failure
  detail and handler, pointer resampling, motion override, error view, input tap, development
  observer) come from the application's configuration, as the first window's do, and a close is
  asked of the window's close guard first and of that handler next, as for the first window.
- **`OpenWindow` owns the window from the call.** Its state is one owner-thread `OpenState`:
  `Opening`, `Open`, `Failed(OpenError)` or `Closed`. `OpenError` carries every cause an open can
  end with, at admission or later: native creation, renderer, mount, a panicked root or installer,
  and `Quitting` when a quit cancels an open still pending. It replaces `AppWindowError` for
  opens. `state()` reads the state and `changed()` is an owner-thread future of its next change.
  `handle() -> Option<WindowHandle>` and `address() -> Option<PresentationAddress>` answer while
  `Open`. Completions that arrive from another thread reach the state through the loop's existing
  mailbox, and the state itself is never locked.
- **Dropping `OpenWindow` asks.** A drop before installation began cancels the open and releases
  its reservation, so no window appears; a drop once the root is mounting lets the open finish and
  then asks. Asking is a close with the new `CloseReason::Owner` ("the code that opened this
  window let it go"), a reason of its own so that its record neither merges with a quit's
  (`CloseReason::Program`) nor settles as consent to one: the window's close guard and its
  close-request handler may refuse; a refused window passes to the loop as if detached, and its
  `PendingClose` resolved with `discard_and_close` closes it. `OpenWindow::close_now(self)` closes
  without asking, for an owner that has decided, and `OpenWindow::detach(self)` gives the window
  to the loop to stay until the user closes it, which a launch callback does with a window it does
  not keep. `Windows::open` is `#[must_use]`. `WindowHandle::request_close` asks with
  `CloseReason::Owner` too (`crates/flui-app/src/app/window_control.rs`), so its refusal is
  recorded as the window's close and never settles as a quit's consent. `WindowHandle::request_user_close`
  asks as `CloseReason::User` for a control the user pressed (the drawn caption close button).
- **Removed.** `WindowPolicy`, `open_window`, `open_secondary_window` and the open variants of
  `AppWindowError` (`NoOwnerLoop`, `UnsupportedPolicy` and the causes `OpenError` now carries) go.
  `Shared` refuses content and has no caller: state shared by windows is ADR-0266 §5's app-scope
  signal graph, and a runtime that draws two presentations is a later record. The production
  paths that serve `Shared` alone go with it. A thread per runtime, if it comes, is a field of
  `NewWindow`, not a policy enum. The change that removes them rewrites every record that still
  teaches `WindowPolicy`: ADR-0043 §4, ADR-0048 (the secondary window's detail and handler),
  ADR-0185's `MainWindowReceipt` paragraph, ADR-0266 §2, ADR-0305's `Shared` consequence,
  `crates/flui-app/README.md` and `docs/plans/specs/release/requirements.md`.
- **Outside this record.** The first window and a resident application's main windows stay the
  runner's. `window_handle(address)` and `request_presentation_close(address)` stay while
  `AppHandle::request_show_main_window` hands out an address, which only they turn into a window.
  A declarative `Window` view is not part of it: replacing another runtime's root from the
  opener's rebuild is an operation no record defines yet.
- **Order of the changes.** `Windows` and its table land in `flui-view` with no host. The runner
  and the headless host install the table next, with the launch callbacks' `Option<Windows>` and
  `CloseReason::Owner`. The last change deletes `unstable-windows` and the records that teach
  `WindowPolicy`, and rewrites the `docs/gaps.md` bullet that ties stabilizing to ADR-0091, since
  the three names it would stabilize are removed instead; ADR-0091's Verification does not wait
  on it.

### Consequences

- Good, because a window cannot outlive its owner by accident, an owner going never loses unsaved
  work, and keeping a window is the explicit `detach`.
- Good, because opening a window needs a `LifecycleContext` or a launch callback, so a call from
  another thread or from `build` does not compile, and `APP_RUNTIME` loses two of its readers.
- Good, because a failure to open has one place to show, the guard's state, instead of a future
  the caller may drop.
- Good, because the window table's rules are written once, in `flui-view`, for every host.
- Bad, because a window opened by a state is asked to close when that state is disposed: a window
  meant to outlive the page that opened it is held higher, or detached.
- Bad, because a second view of the same widget tree (a detached inspector over the same state)
  shares state through signals until a runtime can draw two presentations.
- Bad, because `CloseReason` gains a variant that every close guard's content reads.
- Neutral, because `on_ready` and `on_open_files` change signature.

### Confirmation

Held now:

- `flui-view` tests of the window table over a scripted host that creates no native window
  (`crates/flui-view/tests/windows.rs`): an open reaches `Open` with a handle; a failure reaches
  `Failed` with its cause; a guard dropped before installation leaves no window and releases its
  reservation; one dropped while the root mounts asks the window to close once it is open; one
  dropped while `Open` asks the window to close; `close_now` closes without asking; a detached
  window stays; the 65th open is `TooMany`; `LifecycleContext::windows` returns `None` for a bare
  owner.
- `static_assertions` in `crates/flui-view/src/windows.rs`: `Windows`, `OpenWindow` and
  `OpenChanged` are neither `Send` nor `Sync`.
- Over the headless host (`crates/flui-testing/tests/opened_windows.rs`): a root that panics
  reaches `Failed(Panicked)`; a quit fails a pending open as `Failed(Quitting)` and closes an
  open one; an open pending when the last window closes fails as `LoopGone`; a window whose
  content holds its close guard stays open and owned by the loop, and closes when its
  `PendingClose` is discarded; a drop's record and a quit's record stay apart, and keeping the
  window after a drop does not cancel a quit; `close_now` closes past the guard.
- Over the desktop runner (`crates/flui-app/tests/runner_windows.rs`, `runner_restart.rs`,
  `runner_open.rs`): a window opens from a widget, from `on_ready` and from `on_open_files`; a
  root that panics reaches `Failed(Panicked)` and its window closes; a guard dropped while the
  window opens leaves no window; a held window refuses its owner and `close_now` passes the hold;
  a quit and a user's close read `Closed`; a development restart fails the earlier application's
  pending open as `Failed(Quitting)`, and so does a quit of an open waiting, installing or mounting
  (`an_open_not_finished_fails_as_the_application_ends`). An admitted open holds a window reservation until it is
  cancelled or installed (`window_host_tests`).
- `crates/flui-view/tests/ui/build_context_has_no_windows.rs` (trybuild): `BuildContext` has no
  `windows`.
- `a_runtime_built_without_a_desktop_loop_lends_no_windows` (`window_host_tests`): a UI runtime
  built where no desktop loop runs, as the web, Android and iOS hosts build theirs, lends its
  widgets no `Windows`; on those targets `loop_windows` is `None` alone.
- `git grep -w` finds no `unstable-windows` or `open_secondary_window` outside `docs/plans`, this
  record and the changelog; `WindowPolicy` only in the sentences this record supersedes (ADR-0211
  §4, ADR-0266 §5) and in ADR-0266's context and options; and `open_window` only as
  `flui-native`'s platform call and `flui-testing`'s headless host and capture site.

## Pros and cons of the options

### 1. Stabilize the free functions

- Good, because it is built and tested.
- Bad, because every call finds the loop through thread-local state, the ambient form ADR-0097
  removes elsewhere.
- Bad, because nothing owns the window: GPUI's `WindowHandle` "does not keep the window alive on
  its own" (`window.rs:8717`), and a window its opener forgot stays open.
- Bad, because it publishes `WindowPolicy::Shared`, which refuses content.

### 2. A capability from the context and the launch callbacks with an owning guard

- Good, because it is the shape navigation (ADR-0330) and the window handle (ADR-0237) already
  have: acquired where capabilities are, moved into a callback.
- Good, because the guard gives Compose's lifetime rule (a window lives while its owner does) to
  imperative code, with a typed state, which Compose and Xilem lack.
- Bad, because a guard dropped by mistake asks its window to close, which `#[must_use]` and
  `detach` answer.

### 3. A declarative window view only

- Good, because the window's lifetime is the tree's (Compose's `Window`, Xilem's `window(id, …)`).
- Bad, because a window opened from a callback (a menu's "New window") becomes state a view
  reads, and Xilem makes the caller mint and keep its `WindowId`.
- Bad, because its content is a second runtime's root, and the opener's rebuild would replace it
  across runtimes; Flutter's form, where windows share one tree, has no such step, but its
  `WindowController` is created apart from the `Window` widget that shows it and leaves its
  lifetime to the caller (`_window.dart:84`, `:163`), so an unmounted controller leaks a window.

### 4. Windows declared up front by id

- Good, because the system can restore a window by its id (SwiftUI's scenes).
- Bad, because an id is a string the compiler does not check, the caller gets no handle, and the
  application cannot ask whether a window is open; `dismissWindow` closes only the caller's own
  window.
