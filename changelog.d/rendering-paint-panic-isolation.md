### Added

- **`flui-rendering`**: `PipelineOwner::take_paint_panics` returns the render objects whose
  paint panicked since the last take (`PaintPanic`, `PaintPanicSite`, `TakenPaintPanics`), one
  report per streak of panics, at most `PAINT_PANIC_REPORT_BOUND` (16) per take with the rest
  counted as `unreported`; `flui_rendering::error::error_fill` is the fill a failed paint leaves.
  `FrameRun::paint_panics`, `try_pump` and `testing::unwind` (`unwinds_under`,
  `panics_once_under`: a subscriber that panics once, to unwind a pass or drop a frame) serve
  tests.
- **`flui-runtime`**: `FrameFailureKind::PaintPanic`, a contained failure carrying the render
  object, its id, the site (`paint` or `layer_update`), the policy-filtered text and the count
  left unreported.
- **`flui-protocol`**: `LogEntryKind::PaintPanic` (`paint_panic`) in a window's log; protocol
  0.49.
- **`flui-testing`**: `HeadlessHost::take_paint_panics` and `Tester::take_paint_panics`; a
  paint panic no test took fails the next pump or verb. `HeadlessHost::fail_frames_while` and
  `LaidOut::fail_frames_while` drop a window's frames while a flag is set.

### Changed

- **`flui-rendering`**: a render object whose `paint` or `paint_effects` panics no longer drops
  the frame. Its box is filled with `error_fill`, its subtree is left out of the frame, the hit
  test and the semantics, and it is painted again only when it is marked, laid out or its
  composited layer updates (ADR-0478). A panic while updating a composited layer repaints the
  boundary without the node. `RenderTester::run_frame` and `FrameRun::pump` panic on a paint
  panic; `try_run_frame` returns the run with it.
- **`flui-app`**: a window whose first frame's paint panics fails its open with
  `OpenError::Panicked`, as on the headless host.

### Removed

- **`flui-rendering`**: `PoisonPhase`; `RenderError::Poisoned { render_object }` is a layout
  panic only.
