### Changed

- **`flui-painting`**, **`flui-engine`**: `PointMode::Polygon` draws one open polyline, as
  `dart:ui` does: nothing joins the last point back to the first any more. The polyline is
  stroked as one path, so each corner takes the paint's `stroke_join` and a translucent corner is
  covered once, where Skia and Impeller stroke it segment by segment with no join. A closed
  outline is `Path::polygon`, stroked.

### Fixed

- **`flui-engine`**: a `PointMode::Points` point of `stroke_width` 0 draws a hairline point one
  device pixel across whatever its style and dash pattern, as a stroke of width 0 draws a
  hairline, where it drew nothing.
- **`flui-painting`**: the damage of a stroked path, arc or polygon of points reaches the tip of
  a miter join under `stroke_miter_limit` above 4, so a partial repaint no longer leaves part of
  a long miter stale.
- **`flui-engine`**: a stroke width or a coordinate finite in `f64` but past the `f32` range, or
  carried past it by the canvas transform, draws nothing instead of sending infinite vertices to
  the GPU.
- **`flui-engine`**: a stroke much wider than its segments no longer grows a spike on the inner
  side of a join: `flui-engine` requires lyon_tessellation 1.0.23.
- **`flui-painting`**: a damage extent that a stroke, a transform or a spread carries past the
  `f64` range is unbounded instead of an infinite or `NaN` rect.
