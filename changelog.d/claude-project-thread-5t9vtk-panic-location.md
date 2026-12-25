### Added

- **`flui-protocol`**: a `window.log` entry names the file, line and column a contained panic was
  raised at (`LogEntry::panic_location`, protocol 0.83), in a debug build whose failure detail
  keeps the panic's text (ADR-0537).
- **`flui-foundation`**: `panic::PanicLocation` and `panic::location::install_hook`, which wraps
  the process's panic hook to record where each panic is raised; a catch of `flui_foundation::panic`
  keeps the location of the payload it caught (`FirstPanic::held_location`,
  `CaughtPanic::location`, `RecoveryFailure::location`), and `FirstPanic::resume`,
  `CaughtPanic::raise` and `PanicRecovery::finish` hand it to the next catch. A build without
  `debug_assertions` records nothing.
- **`flui-runtime`**: `FrameFailureKind`'s panic variants carry `panic_location`. The runtime
  installs the hook when it hands a window to the development agent.
- **`flui-view`**: `owner::RecoveredPanic::panic_location`, where a contained lifecycle panic was
  raised.
- **`flui-rendering`**: `pipeline::PaintPanic::panic_location`, where a contained paint panic was
  raised.

### Changed

- **`flui-runtime`**: `UiRuntime::report_contained_panic` takes the panic's location beside its
  payload.
- **`flui-protocol`**: `Event::WindowLogEntryAdded` holds a `Box<LogEntryAdded>`.
- **`flui-engine`**: a slot's `SlotFailure::Panicked` holds a `CaughtPanic`, so a panic of a
  window's raster commands keeps where it was raised.
- **`flui-runtime`**: `ViewHitTest::Answered`'s panic is a `CaughtPanic`.
