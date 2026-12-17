### Added

- **`flui-rendering`**: `PipelineOwner::take_paint_panics` returns the render objects whose
  paint panicked since the last take (`PaintPanic`, `PaintPanicSite`, `TakenPaintPanics`), one
  report per streak of panics, at most `PAINT_PANIC_REPORT_BOUND` (16) per take with the rest
  counted as `unreported`; `flui_rendering::error::error_fill` is the fill a failed paint leaves.
  `flui::rendering` re-exports each, and `flui_sdk::hooks` the report types.
  `FrameRun::paint_panics` and `testing::unwind` (`unwinds_under`, `panics_once_under`: a
  subscriber that panics once, to unwind a pass or drop a frame) serve tests.
- **`flui-sdk`**: `PluginPipeline::take_paint_panics`; `flui-hot-reload`'s `app_plugin!` writes
  each plugin render object whose paint panicked where it writes a frame error.
- **`flui-runtime`**: `FrameFailureKind::PaintPanic`, a contained failure carrying the render
  object, its id, the site (`paint` or `layer_update`), the policy-filtered text and the count
  left unreported.
- **`flui-protocol`**: `LogEntryKind::PaintPanic` (`paint_panic`) in a window's log; protocol
  0.49.
- **`flui-testing`**: `HeadlessHost::take_paint_panics` and `Tester::take_paint_panics`
  (`PaintPanicSeen`, re-exported as `flui::testing::PaintPanicSeen`); a paint panic no test took
  fails the next pump or verb. `HeadlessHost::fail_frames_while` and `LaidOut::fail_frames_while`
  drop a window's frames while a flag is set.

### Changed

- **`flui-rendering`**: a render object whose `paint` or `paint_effects` panics fails no frame.
  Its box is filled with `error_fill`, its subtree is left out of the frame, the hit test and
  the semantics, and it is painted again only when it is marked, laid out or its composited
  layer updates (ADR-0478). A panic while updating a composited layer repaints the boundary
  without the node. Every `RenderTester` runner that paints (`run_frame`, `run_to_paint`,
  `run_to_semantics`, `edit_and_run_again`, `FrameRun::pump`) panics on a paint panic;
  `try_run_frame` and `FrameRun::try_pump` keep it in the run, a failed frame's included.
- **`flui-rendering`**: `RenderError::Poisoned` has no `phase` field and
  `RenderError::poisoned(render_object)` no phase argument: it is a layout panic only, shown as
  "render object {render_object} panicked during layout".
- **`flui-app`**: a window whose first frame's paint panics fails its open with
  `OpenError::Panicked`, as on the headless host.

### Removed

- **`flui-rendering`**: `PoisonPhase`.
