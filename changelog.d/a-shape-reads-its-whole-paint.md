### Fixed

- `Canvas::draw_drrect` strokes the contours of both its shapes under a stroke paint; it filled the ring whatever the paint's style. Its bounds and its damage hold the inner contour's stroke.
- An arc and a double rounded rectangle whose paint holds a `MaskFilter` draw blurred, filled, stroked and through a shader; the filter was dropped and counted in `RefusedOps::dropped_mask_filters`, which now counts images, atlases and vertex meshes alone.
- A circle and an oval filled with `Paint::with_anti_alias(false)` have hard edges.
