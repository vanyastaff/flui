### Added

- **`flui-layer`**: `LineTrack`, a line lit in parts whose ends move by the keys of a round (`LitLine`,
  `LitPart`, `LineFigure`, `PhaseKeys`, `PhaseLeg`), drawn by `PictureMotionLayer`
  ([ADR-0605](/docs/adr/ADR-0605-a-line-lit-in-parts-moves-by-the-ends-of-its-parts-and-one-layer-draws-any-picture-that-is-a-function-of-time.md)).
- **`flui-rendering`**: `CustomPaintContext::draw_moving_line` and `PaintContext::draw_moving_line`.
- **`flui-widgets`**: `RepeatingMotion::shown` tells a painter how a motion that repeats is shown, a
  `RepeatingPhase`: by the raster side, by the tree, or still.

### Changed

- **`flui-widgets`**, **`flui-material`**: `ActivityIndicator`, an indeterminate `CircularProgressIndicator`
  and an indeterminate `LinearProgressIndicator` go on while the UI thread is busy, and the tree makes no
  frame for them however long they show.

### Fixed

- **`flui-material`**: the bar of a `LinearProgressIndicator` in a box higher than 4 dp is as thick as its
  track, in place of filling the box.
