### Added

- **`flui-view`**: `CloseReason::Owner` (also `flui::view::CloseReason` and
  `flui::app::CloseReason`), the close of one window that the code holding its handle asks for.
  A window's close guard and its close-request handler may refuse it like the user's close, and
  its `PendingClose` resolved with `discard_and_close` closes the window. Its record is its own: it
  neither answers a quit's `CloseReason::Program` close nor cancels the quit when the window stays
  open for it
  ([ADR-0446](/docs/adr/ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md)).

### Changed

- **`flui-app`**: `WindowHandle::request_close` asks the window's guard and close-request handler
  with `CloseReason::Owner` instead of `CloseReason::Program`. A refusal was recorded as a quit's
  close: carried out, it closed nothing and consented to a quit nobody asked for, and kept open,
  it cancelled a later quit. A handler that tells the two apart reads `Owner` now, and a quit
  asked after a refused close still asks the window with `Program`.
