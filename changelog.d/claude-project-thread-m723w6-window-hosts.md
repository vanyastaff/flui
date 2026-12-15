### Added

- **`flui-app`**: the desktop runner installs one window table per loop, so `LifecycleContext::windows`
  opens a window from any window's widgets. An open starts at the next owner turn and installs in a UI
  runtime of its own; dropping its `OpenWindow` asks the window with `CloseReason::Owner`,
  `close_now` closes it past its guard, and a quit fails an open not yet installed as
  `OpenError::Quitting` and refuses a new one with it. Android, iOS and the web answer `None`
  ([ADR-0446](/docs/adr/ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md)).
- **`flui-testing`**: `HeadlessHost` installs the window table: a window its widgets open is installed at
  the next pump, and `HeadlessHost::window_at` finds the window at an `OpenWindow`'s address.

### Changed

- **`flui-app`**: `Application::on_ready` and `Application::on_open_files` callbacks take a second
  argument, the loop's `Option<Windows>`: `Some` on the desktop, `None` where the platform opens no
  second window. A closure that ignores it writes `|handle, _|`.
