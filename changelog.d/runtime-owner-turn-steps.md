### Added

- `HeadlessWindow::with_close_request_handler` and `TestWindow::close_request_handler`: a headless
  test answers a window's close requests with the application's `CloseRequestCallback`, asked
  after the window's close guard for a close or a quit and first at the session's end, as a
  runner asks it.
- `HeadlessWindow::in_browser` and `TestWindow::in_browser`: a headless host plays a browser's
  page on any build target, with the web runner's built-ins (no primary selection), no close put
  to a window's guard or handler, and a session end that delivers its notice alone. The window
  system is the host's: `HeadlessHost::try_open_window` refuses a window that plays another with
  `WindowSystemMismatch`, and `open_window` panics with it.

### Changed

- A headless host answers closes, quits and session ends through the same steps a runner does:
  a session-end query reaches the subscribers as `HostNotice::SessionEnding` and a block they take
  holds the session, a cancel is heard as `HostNotice::SessionEndCancelled`, a desktop session end
  writes the documents before the windows are torn down, and on Android and iOS a window's close
  is never put to its guard or handler, since the platform never asks.
- A headless session end spends its budget on the host's manual clock, so a slow test run no
  longer leaves the windows open and the host unretired.
- `request_presentation_close` returns `PresentationCloseError`: `NoHostedRuntime` for a thread
  that runs no loop, and `Close` carrying the window's `CloseRequestError`.

### Removed

- `CloseRequestError::NoHostedRuntime`: a thread that runs no loop is refused with
  `PresentationCloseError::NoHostedRuntime`.

### Fixed

- A quit whose consultation panics (a close handler that closes its own window and whose capture
  panics as it drops) is cancelled, with nothing of the host run while the panic unwinds, and the
  panic resumes once the quit is finished; the next quit is asked again and a Dock reopen is no
  longer held. The headless turn runs its later steps, the documents' write included, past that
  panic.
- A log subscriber that fails on the router's report of a close handler's panic no longer reaches
  whoever asked the router: the report is contained where it is made.
- A close-guard hold released inside a headless turn owes the host a turn, so
  `pump_until_settled` and the tester carry out a quit that waited for it.
