### Added

- **`flui-widgets`**: `AnimatedBackdropBlur::lens` shows the blurred backdrop through a `GlassLens` and moves
  its corners, bevel, depth, colours and light to a new one, with no frame of the tree
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-layer`**: `LensTrack`, the motion of a lens, and `LensMix`, a lens between two.
- **`flui-objects`**: `RenderAnimatedBackdropBlur::with_lens` and `with_lens_track`.

### Changed

- **`flui-layer`**, **`flui-rendering`**: `BackdropFilterLayer::lens` answers the `LensTrack` of the pane, a
  still one where the lens does not move, and `lens_at` the lens at a time.
  `PaintContext::with_backdrop_filter` takes a `LensTrack`, and so does `BackdropFilterLayer::with_lens`
  beside a `GlassLens`: `with_lens(None)` names the type.
- **`flui-layer`**: `MeshTrack::try_sent` refuses a fade that is no longer at one as the mesh is sent.

### Fixed

- **`flui-engine`**: the light of a lens wider than its bevel is drawn over its whole width.
- **`flui-layer`**: a `MeshTrack` made of numbers near the ends of their range draws a mesh.
