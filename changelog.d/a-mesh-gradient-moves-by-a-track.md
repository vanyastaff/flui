### Added

- **`flui-widgets`**: `AnimatedMeshGradient` moves to a new mesh gradient, each point and colour its
  own way, and turned elsewhere midway keeps the speed it has. `DriftingMeshGradient` sways between
  meshes without end, for a living background. The raster side draws both with no frame of the tree
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-layer`**: `MeshTrack` and `MeshMotionLayer`.
- **`flui-rendering`**: `PaintContext::draw_moving_mesh`, and `Tracked::showing` for a value with no
  default.

### Changed

- **`flui-painting`**: a `GlassLens` with no bevel stated takes a fifth of its pane's shorter side, at
  most 20, so a line of text behind a low pane stays legible.
