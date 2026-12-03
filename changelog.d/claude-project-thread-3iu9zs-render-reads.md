### Added

- **`flui-rendering`** (`testing`): `RenderReads`, the typed reads of a mounted render tree on
  every run of a `RenderTester` (`only::<R>()`, `render_all::<R>()`, `read_all`, `geometry` and
  `read` at a node), by the names `flui_testing`'s `Frame` reads a window's frame with, and
  `FrameRun::draw_list()` and `FrameRun::draw_commands(at)`, the frame's draw commands as a typed
  `DrawList` with `count`, `position`, `clips`, `rects`, `texts` and `colors`. `RenderGeometry`
  and `DrawList` live in `flui_rendering::testing::frame`; `flui_testing` re-exports them.

### Removed

- **`flui-rendering`** (`testing`): `FrameRun::display_commands`, `PaintRun::display_commands`,
  `assert_paints_any`, `DrawKind`, `DrawCommandSummary`, `collect_commands`, `commands_of` and
  `assert_any`. A test reads `FrameRun::draw_list()` and matches `DrawOp`.

### Fixed

- **`flui-rendering`**: `PipelineOwner::transform_to` places the subtree of a follower where its
  leader puts it, as the hit test and `presented_placement` do. It mapped a box under a
  `RenderFollowerLayer` to where the box was laid out, so a rectangle read for a menu, a focus
  ring or a test's tap stood apart from what was drawn.
