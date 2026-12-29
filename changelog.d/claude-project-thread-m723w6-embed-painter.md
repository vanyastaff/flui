### Added

- **`flui-embed`**: `EmbeddedPainter` (feature `wgpu-31`) draws an interface's frames on a `wgpu` device the
  application made, into a texture it keeps: a change redraws its damage alone, `texture` is what the
  application samples, and `composite` lays it over a target, decoding its colours for one that stores
  light. `EmbeddedUi::link` makes the `PaintLink` a painter is made with, on any thread.
- **`examples/host_loop`**: an application with a loop and a device of its own, a turning cube, shows an
  interface over its picture and on a face of the cube.
