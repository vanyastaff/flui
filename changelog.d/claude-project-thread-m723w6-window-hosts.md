### Added

- **`flui-app`**: the desktop runner installs one window table per loop, so `LifecycleContext::windows`
  opens a window from any window's widgets. An open holds a window reservation from its admission,
  so `ExitPolicy::OnLastWindowClosed` keeps the loop for it; it starts at the next owner turn,
  installs in a UI runtime of its own and reads `Open` after the first frame that builds its root
  (a window whose frames are off waits for them, and one a scene plugin draws is answered at the
  plugin's first scene), or `Failed(OpenError::Panicked)`, with its window closed, when its root
  panicked while mounting.
  Dropping its `OpenWindow` asks the window with `CloseReason::Owner`, `close_now` closes it past
  its guard, and a quit or a development restart fails an open not yet answered as
  `OpenError::Quitting`; a quit refuses a new one with it. Android, iOS and the web answer `None`
  ([ADR-0446](/docs/adr/ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md)).
- **`flui-testing`**: `HeadlessHost` installs the window table: a window its widgets open is installed at
  the next pump, a quit fails an open still waiting or mounting as `OpenError::Quitting`, and
  `HeadlessHost::window_at` finds the window at an `OpenWindow`'s address.
- **`flui-runtime`**: `FrameFailureHandlerFactory::install_beside` installs the factory's handler with
  a watcher that sees each report first.

### Changed

- **`flui-app`**: `Application::on_ready` and `Application::on_open_files` callbacks take a second
  argument, the loop's `Option<Windows>`: `Some` on the desktop, `None` where the platform opens no
  second window. A closure that ignores it writes `|handle, _|`.
