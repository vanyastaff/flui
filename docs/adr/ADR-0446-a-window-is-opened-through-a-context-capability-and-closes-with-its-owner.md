# ADR-0446: A window is opened through a context capability and closes with its owner

- **Status:** Proposed (2026-12-14)
- **Date:** 2026-12-14
- **Supersedes (when accepted):** [ADR-0237](ADR-0237-window-state-and-host-notices.md) §4's last
  three sentences (an opened window's address turned into a handle by `flui_app::window_handle`);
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
| `open_window(config, policy, root) -> Result<WindowRequest, AppWindowError>` mounts `root` in a new UI runtime with its own renderer; `open_secondary_window(config, policy)` opens a window with no content and no renderer | `crates/flui-app/src/app/runner/secondary_window.rs` |
| Both find the loop through `host::APP_RUNTIME`; a call off the loop is `AppWindowError::NoOwnerLoop` | the same file |
| `open_window` returns before the window exists: native creation can wait for the window's recalled placement, installation waits for the next owner turn, and a renderer, mount or panic failure reaches the caller only through the `WindowRequest` future | `open_window_with_content_impl`, `push_completion`, `WindowRequest` in `application_control.rs` |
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
- One owner thread (ADR-0266): every type is `!Send`, and nothing in it locks.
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

- **Where the types live.** `flui-view` holds `Windows`, `OpenWindow`, its state
  `OpenState`, `OpenError` and the description `NewWindow`, behind a `dyn` opener the
  runtime host installs in each UI runtime it hosts, as it installs the window a presentation is
  in. The opener takes the root as a `BoxedView`. `flui-app` implements it.
- **Reaching it.** `LifecycleContext::windows(&self) -> Option<Windows>`; `BuildContext` has no
  such method. Every owner-thread launch callback (`on_ready`, `on_open_files`, a later instance's
  launch) receives the same `Option<Windows>` beside what it receives today. `None` on a host that opens no second
  window (Android, iOS, the web) and for a bare owner. The headless host opens windows, so
  `flui_testing::scenario::Tester` tests an application's windows.
- **`Windows`** is `Clone` and `!Send`, a weak reference to the loop's window table, as
  `WindowHandle` is to one window. `Windows::open(&self, window: NewWindow, root: impl View) ->
  Result<OpenWindow, OpenError>` admits the open at once: `OpenError::LoopGone` after the loop
  shut down, `OpenError::Quitting` while the application quits, `OpenError::TooMany` past the
  loop's bound on open windows, so a window that opens itself does not open without end. Each
  window is isolated (ADR-0266): its own UI runtime, state, `GlobalKey` scope and scheduler, and its own renderer slot on the
  shared `GpuContext` (ADR-0091 §3).
- **`NewWindow`** describes the native window: title, size, its OS options (ADR-0254). The
  runtime settings a window takes today from `AppConfig` (frame-failure detail and handler,
  pointer resampling, motion override, error view, input tap, development observer) come from the
  application's configuration, as the first window's do. A window's veto over its close is its
  content's close guard, as for the first window.
- **`OpenWindow` owns the window from the call.** Its state is one `OpenState`:
  `Opening`, `Open`, `Failed(OpenError)` with today's causes (native creation, renderer, mount, a
  panicked root or installer), or `Closed`. `state()` reads it and `changed()` is a future of
  the next change, as `WindowRequest` is today. `handle() -> Option<WindowHandle>` and
  `address() -> Option<PresentationAddress>` answer while `Open`.
- **Dropping `OpenWindow` asks.** A drop while `Opening` cancels the queued installation and
  releases its reservation, so no window appears. A drop while `Open` asks the window to close
  with `CloseReason::Program`: its close guard may refuse, and a refused window is handed to the
  loop as if detached, its `PendingClose` resolved by its own content. `OpenWindow::close_now(self)`
  closes it without asking, for an owner that has decided, and `OpenWindow::detach(self)` gives
  it to the loop to stay until the user closes it. `Windows::open` is `#[must_use]`.
- **Removed.** `WindowPolicy`, `open_window`, `open_secondary_window` and `AppWindowError`'s
  `NoOwnerLoop` and `UnsupportedPolicy` go. `Shared` refuses content and has no caller: state
  shared by windows is ADR-0266 §5's app-scope signal graph, and a runtime that draws two
  presentations is a later record. The production paths that serve `Shared` alone go with it. A
  thread per runtime, if it comes, is a field of `NewWindow`, not a policy enum.
- **The first window.** `run_app` opens it and owns it. `window_handle(address)` and
  `request_presentation_close(address)` are deprecated in the change that lands `Windows`
  (`docs/gaps.md` names what still reaches a window by address); the first window's content uses
  `LifecycleContext::window()`.
- **Order of the changes.** The verification ADR-0091 asks for lands first; the change that lands
  `Windows` deletes `unstable-windows`, which `docs/gaps.md` ties to that verification. A
  declarative `Window` view is not part of this record: replacing another runtime's root from the
  opener's rebuild is an operation no record defines yet.

### Consequences

- Good, because a window cannot outlive its owner by accident, an owner going never loses unsaved
  work, and keeping a window is the explicit `detach`.
- Good, because opening a window needs a `LifecycleContext` or a launch callback, so a call from
  another thread or from `build` does not compile, and `APP_RUNTIME` loses two of its readers.
- Good, because a failure to open has one place to show, the guard's state, instead of a future
  the caller may drop.
- Bad, because a window opened by a state is asked to close when that state is disposed: a window
  meant to outlive the page that opened it is held higher, or detached.
- Bad, because a second view of the same widget tree (a detached inspector over the same state)
  shares state through signals until a runtime can draw two presentations.
- Neutral, because `on_ready` and `on_open_files` change signature.

### Confirmation

- `flui-app` tests through `Tester` over `Headless`: an open reaches `Open` with a handle; a root
  that panics reaches `Failed` with its cause; a guard dropped while `Opening` leaves no window
  and releases its reservation; a guard dropped while `Open` closes the window, and one whose
  content holds its close guard stays open and owned by the loop; `close_now` closes past the
  guard; a detached window stays; a drop while a quit is deferred leaves the quit waiting for that
  window.
- `LifecycleContext::windows` returns `None` on the web host and for a bare owner, and `on_ready`
  opens a window on the headless host.
- trybuild: `BuildContext` has no `windows`; `Windows` and `OpenWindow` are not `Send`.
- `rg` finds no `unstable-windows`, `WindowPolicy`, `open_window` or `open_secondary_window`
  outside `docs/plans`, its trybuild cases and `compile_fail` doctest included, and the ADR-0091
  §3–§5 bullet of `docs/gaps.md` is gone.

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
