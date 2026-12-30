### Added

- **`flui-widgets`**: `AnimatedDecoratedBox` moves to a new decoration, its fill, gradient, border,
  corners and shadows at once, and turned elsewhere midway goes on from where it is, at the speed it
  has where the decorations have the same parts.
  `RepeatingDecoratedBox` moves one between two without end: a rim of colors that turns, a glow that
  breathes. The raster side draws both with no frame of the tree
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-objects`**: `RenderAnimatedDecoratedBox::with_track`.
- **`flui-layer`**: `DecorationTrack` and `DecorationMotionLayer`.
- **`flui-painting`**: `BoxDecoration::blends_evenly_with`.
- **`flui-rendering`**: `PaintContext::draw_moving_decoration`.

### Changed

- **`flui-painting`**: `BoxDecoration::lerp` keeps the box filled on the way between gradients that
  cover it: a color takes on the stops of a gradient in place of going out as the gradient fades in,
  and a gradient evens out into one color before one of another kind comes out of it.
