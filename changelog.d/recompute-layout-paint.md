### Added

- `flui_rendering::testing::stale::RenderUnmarked`, a leaf box that reads a knob without
  marking itself (its width, its intrinsic width or its colour), and
  `flui_view::testing::stale::Unmarked`, the view that mounts it: a test plants a stale
  `Layout` or `Paint` result and holds `Tester::recompute` to naming it. `flui-view`'s `testing`
  feature now turns on `flui-rendering`'s.
