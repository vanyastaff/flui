### Added

- `flui_testing::perf::WindowMeasure`, what `Tester::measure` returns: `cost()` and `report()`, a
  `FrameReport` of the whole window, so the frames an action, an `expect` or a settle runs and the
  hit test of a delivered input count there.
- `FrameReport` counts `elements_mounted` and `elements_unmounted` in its build section and a
  `probes` section (`ProbeReport`: `render_objects_created`, `hit_test_nodes_visited`,
  `paragraphs_shaped`); the five are perf baseline keys.
- `BuildOwner::build_totals` and `BuildTotals` in `flui-view`: what an owner built and its tree
  mounted and unmounted since it was made, every build pass of a frame kept.
  `FrameBuildReport` gains `elements_mounted` and `elements_unmounted`.
- `PipelineOwner::probes` and `PipelineProbes` in `flui-rendering`, under its `testing` feature:
  render objects inserted and render nodes hit-tested since the owner was made.

### Changed

- `Tester::measure` returns `WindowMeasure` instead of `Cost`; a hold takes `measured.cost()`.
- `Frame::report` is the difference of the window's running totals across the frames it reports,
  so a frame that builds twice counts both build passes.

### Removed

- `BuildOwner::clear_frame_build_report_for_test`: the frame report is computed from
  `BuildOwner::build_totals`.
