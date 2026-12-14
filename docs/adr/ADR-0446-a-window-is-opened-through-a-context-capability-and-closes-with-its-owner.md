# ADR-0446: A window is opened through a context capability and closes with its owner

- **Status:** Proposed (2026-12-14)
- **Date:** 2026-12-14
- **Related:** [ADR-0091](ADR-0091-one-owner-thread-isolated-realms-raster-thread.md) §3–§5 (the
  windows this publishes share one `GpuContext`), [ADR-0266](ADR-0266-one-owner-thread-ui-runtimes-isolate.md)
  (a UI runtime is a unit of isolation), [ADR-0237](ADR-0237-window-state-and-host-notices.md)
  (`WindowHandle`, the capability for the window an element is in),
  [ADR-0078](ADR-0078-rules-live-in-types-and-lints.md) (capabilities are acquired only from a
  `LifecycleContext`), [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no ambient state),
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (a capability
  reached from the context, moved into a callback)
- **Sources:** `flutter/flutter@3.50.3` `packages/flutter/lib/src/widgets/_window.dart`;
  `zed-industries/gpui@bcf01c8` `crates/gpui/src/app.rs:1774`, `crates/gpui/src/window.rs:8717`;
  `linebender/xilem@0762143` `xilem/src/window_view.rs:34`; Compose Multiplatform,
  [top-level windows management](https://kotlinlang.org/docs/multiplatform/compose-desktop-top-level-windows-management.html);
  SwiftUI `OpenWindowAction`

## Context and problem statement

An application opens a window beyond its first with free functions that only the
`unstable-windows` feature publishes. They find the loop through the owner thread's
`APP_RUNTIME` slot, so the wrong call (from another thread, before the loop runs, after it quit)
compiles and fails at run time, and nothing owns the window they open: it stays until the user
closes it or someone calls `request_presentation_close` with its address. How does a stable
application open a window, and who owns it?

| Fact on `main` | Where |
|:--|:--|
| `open_window(config, policy, root) -> Result<WindowRequest, AppWindowError>` mounts `root` in a new UI runtime and its own renderer; `open_secondary_window(config, policy)` opens a window with no content and no renderer | `crates/flui-app/src/app/runner/secondary_window.rs` |
| Both find the loop through `host::APP_RUNTIME`; a call off the loop is `AppWindowError::NoOwnerLoop` | the same file, `open_window_with_content_impl` |
| `WindowPolicy::Shared` refuses content (`AppWindowError::UnsupportedPolicy`): a UI runtime draws one presentation | `crates/flui-app/src/app/runtime.rs` |
| An element reaches its own window through `LifecycleContext::window() -> Option<WindowHandle>`, a weak capability, and closes it with `request_presentation_close(address)`, another free function | `crates/flui-view/src/window_handle.rs`, `crates/flui-app/src/app/runner/mod.rs` |
| Only desktop hosts open a second window; Android, iOS and the web have one | the `cfg` on both functions |

## Decision drivers

- No ambient state: opening a window is a capability a caller holds, as navigation (ADR-0330) and
  a window's own commands (ADR-0237) are, and the wrong call does not compile (ADR-0078).
- One owner for each window: a window opened by the application closes when that owner goes, so a
  forgotten window is not left on screen with nothing to close it.
- A typed handle to change and close it, checked against a window that already closed.
- One owner thread (ADR-0266): the capability is `!Send`, and nothing in it locks.
- Hosts that cannot open a second window say so with a typed answer, not a missing symbol.
- No public stub: a policy or variant the code refuses is not published.

## Considered options

1. **Stabilize the free functions** as they are, with `WindowPolicy`.
2. **A capability from the context that returns an owning guard.** `LifecycleContext::windows()`
   returns `Option<Windows>`; `Windows::open(WindowSpec, root) -> Result<OpenWindow, OpenError>`
   returns a guard that closes its window when dropped and lends a `WindowHandle`.
3. **A declarative window view only**, as Compose and Xilem have it: a `Window` view in the tree
   opens its window while it is mounted and closes it when it leaves.

## Decision

Chosen option: 2, with option 3 built on it as a widget, because it is the only one that holds
every driver: the guard ties the window to an owner value, the handle is typed, and the
capability is reached only where capabilities are (ADR-0078). A declarative `Window` view is a
stateful view whose state holds the guard, so it costs no second mechanism.

- `LifecycleContext::windows(&self) -> Option<Windows>`. `None` on a host that opens no second
  window (Android, iOS, the web, headless without a window factory) and for a bare owner. The
  runtime host installs it in every UI runtime it hosts, as it installs the window a presentation
  is in. `BuildContext` has no such method.
- `Windows` is `Clone` and `!Send`: a weak reference to the loop's window table, as
  `WindowHandle` is to one window. A call after the loop shut down is
  `OpenError::LoopGone`; a call while the application quits is `OpenError::Quitting`.
- `Windows::open(&self, spec: WindowSpec, root: impl View) -> Result<OpenWindow, OpenError>`
  mounts `root` in a new UI runtime with its own renderer slot on the shared `GpuContext`
  (ADR-0091 §3). Each window is isolated (ADR-0266): its own state, `GlobalKey` scope and
  scheduler. `WindowSpec` is a description type built with bare-named methods (ADR-0325): title,
  size, its OS options, and the per-window settings `AppConfig` carries today (close-request
  handler, frame-failure detail, pointer resampling, motion override). Native creation may finish
  later: the guard exists at once and its window's first state arrives through its handle.
- `OpenWindow` owns the window. Dropping it closes the window as `request_presentation_close`
  does: no close-request handler is asked, since the owner decided. `OpenWindow::handle()`
  returns the window's `WindowHandle` (ADR-0237), whose commands already fail with a typed error
  once the window is gone. `OpenWindow::closed()` reads whether the user or the system closed it
  first, and `OpenWindow::address()` its `PresentationAddress`. `OpenWindow::detach(self)` gives
  the window to the loop, to stay until the user closes it, for the "open a document window and
  forget it" case, and says so at the call.
- `flui-widgets` adds a `Window` view: `Window::new(spec, child)` opens its window in
  `create_state` and closes it when its element unmounts. A spec change applies through the
  handle (title, size); a child change rebuilds the window's root.
- `WindowPolicy`, `open_window`, `open_secondary_window` and the `unstable-windows` feature are
  deleted. `Shared` refuses content and no caller uses it; a window that shares a runtime is the
  multi-presentation work of a later ADR, not a variant published before it works. The bare
  window with no content has no caller outside its own tests.
- `request_presentation_close` and `window_handle(address)` stay for a window the application did
  not open through a guard (its first window); their removal in favour of the first window's own
  capability is outside this record.

### Consequences

- Good, because a window cannot outlive its owner by accident, and keeping it is the explicit
  `detach`.
- Good, because opening a window needs a `LifecycleContext`, so a call from another thread or
  from `build` does not compile, and `APP_RUNTIME` loses two of its readers.
- Good, because the declarative view and the imperative guard are one mechanism.
- Bad, because a window opened by a state is closed when that state is disposed: a window meant
  to outlive the page that opened it is held higher, or detached.
- Bad, because `Shared` goes: a second view of the same widget tree (a detached inspector over the
  same state) shares state through signals the two runtimes both hold, until a runtime can draw
  two presentations.
- Neutral, because the first window stays the runner's: `run_app` opens it and owns it.

### Confirmation

- A test of `flui-app` opens a window through `Windows::open`, drops the guard and finds the window
  closed with no close-request handler asked; a detached window stays.
- A test opens a window through the `Window` view, unmounts it and finds the window closed.
- `LifecycleContext::windows` returns `None` on the headless host without a window factory and on
  the web.
- trybuild: `BuildContext` has no `windows`; `Windows` and `OpenWindow` are not `Send`.
- The `unstable-windows` feature, `WindowPolicy`, `open_window` and `open_secondary_window` are
  gone (`rg`), and the ADR-0091 §3–§5 bullet of `docs/gaps.md` names only the Verification checks
  left.

## Pros and cons of the options

### 1. Stabilize the free functions

- Good, because it is built and tested.
- Bad, because every call finds the loop through thread-local state, the ambient form ADR-0097
  removes elsewhere.
- Bad, because nothing owns the window, as GPUI's `WindowHandle`, which "does not keep the window
  alive on its own" (`window.rs:8717`), leaves a window open that its opener forgot.
- Bad, because it publishes `WindowPolicy::Shared`, which refuses content.

### 2. A capability from the context with an owning guard

- Good, because it is the shape navigation (ADR-0330) and the window handle (ADR-0237) already
  have: acquired in a lifecycle hook, moved into a callback.
- Good, because the guard gives Compose's lifetime rule (a window lives while its owner does)
  to imperative code too, and a typed handle, which Compose and Xilem lack.
- Bad, because a guard dropped by mistake closes a window, which `#[must_use]` on `open` and
  `detach` answer.

### 3. A declarative window view only

- Good, because the window's lifetime is the tree's, with nothing to drop by hand (Compose's
  `Window`, Xilem's `window(id, …)`).
- Bad, because a window opened from a callback (a menu's "New window") has to be modelled as
  state that a view reads, and Xilem's form makes the caller mint and keep its `WindowId`.
- Bad, because Flutter 3.50's form shows the split it invites: a `WindowController` created apart
  from the `Window` widget that shows it, whose doc leaves its lifetime to the caller
  (`_window.dart:84`, `:163`), so an unmounted controller leaks a native window.
