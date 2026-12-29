### Added

- **`flui-widgets`**: `AnimatedMeshGradient` moves to a new mesh gradient, each point and colour its
  own way, and turned elsewhere midway keeps the speed it has. `DriftingMeshGradient` sways between
  meshes without end, for a living background. The raster side draws both with no frame of the tree
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-objects`**: `RenderAnimatedMeshGradient`.
- **`flui-layer`**: `MeshTrack` and `MeshMotionLayer`.
- **`flui-rendering`**: `PaintContext::draw_moving_mesh`, `Tracked::showing` for a value with no
  default, and `ShownCommand::mesh` for tests.

### Changed

- **`flui-painting`**: a `GlassLens` with no bevel stated takes a fifth of its pane's shorter side, at
  most 20, so a line of text behind a low pane stays legible. With no depth stated it is 1.8 widths of
  the bevel in place of 36: a stated bevel of 4 reads 7.2 further inside. `LensParts::bevel` and
  `LensParts::depth` are `Option`s, and `LensParts::rim_over` tells both for a pane.
