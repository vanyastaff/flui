### Added

- **`flui-painting`**: `LinePattern` lays dashes or arrows along the lines of a `LineMesh`, in widths of the line.
  `LineWidth::patterned` makes a `LineStroke` of a width and a pattern. Another pattern or another zoom sends no point to the
  GPU, and a line cut in two shows no seam in its dashes
  ([ADR-0630](/docs/adr/ADR-0630-a-dash-and-an-arrow-are-a-pattern-that-the-gpu-lays-along-a-line-by-its-length.md)).
- **`flui-map`**: `MapLayer::pattern` gives the lines of a layer dashes or arrows. `MapStyle::streets` dashes footpaths
  and the borders of regions and states, and points along streets of one way from zoom 16 on.

### Changed

- **`flui-painting`**: `Canvas::draw_line_mesh` takes `impl Into<LineStroke>`, which a `LineWidth` is, and `DrawnLines` holds a
  `stroke` in place of its `width`.

### Fixed

- **`flui-map`**: a map zoomed out fast, and one flown to a place far away, showed bare ground until its tiles came. It now
  asks for the tiles of every other level above the view, and has something to show under it all the way where the source
  begins with the level of the whole world.
