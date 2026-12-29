### Added

- **`flui-embed`**: `EmbeddedPainter` (feature `wgpu-31`) draws an interface's frames on a `wgpu` device the
  application made, into a texture it keeps: a change redraws its damage alone, `texture` is what the
  application samples, and `composite` lays it over a target. `EmbeddedUi::link` makes the `PaintLink` a
  painter is made with, on any thread.
