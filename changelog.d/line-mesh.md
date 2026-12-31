### Added

- `flui-painting`: `LineMesh`, polylines made once on any thread that stay on the GPU while they are drawn, and
  `Canvas::draw_line_mesh`, which draws them in a width and a colour given at each draw. `LineWidth` is of
  the canvas, of the screen, or of the screen by the scale (`WidthStops`), so a map or a chart of a hundred
  thousand segments is zoomed and restyled without a point cut or uploaded again (ADR-0621).
- `flui-painting`: `DisplayList::physical_reach` and `DisplayList::extent_at_any_scale`, for a reader of the
  extent of lines whose width is one of the screen.
- `flui-foundation`: `MemoryHolderKind::LineMeshes`.
