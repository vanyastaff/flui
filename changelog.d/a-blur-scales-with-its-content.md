### Added

- **`flui-painting`**: `ImageFilter::local_reach` answers how far a filter draws past its input, as a
  `LocalReach` with two lengths of the filter's own space and the device pixels past them, and `None` for a
  filter that no length bounds
  ([ADR-0447](/docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).
- **`flui-engine`**: a `filter_kernel_bounded` event, at the debug level, says once for its layer that a
  blur or a morphology is turned or sheared off the device axes and is drawn by the kernel on them that
  bounds it.

### Changed

- **`flui-layer`, `flui-engine`**: the sigma or radius of an `ImageFilterLayer` is a length of the layer's
  space, as a backdrop filter's is: a blur of 4 is drawn with 8 device pixels at a pixel ratio of 2, and
  shrinks with the content under a transform that shrinks it. It was device pixels whatever scaled the
  layer. A chain of blurs that reads more than a texture holds, as one under a zoom does, is drawn from the
  part of its input around the window, where the whole frame was refused
  ([ADR-0447](/docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).

### Fixed

- **`flui-layer`**: a tint, a colour matrix that paints transparent pixels or a blur with clamped, repeated
  or mirrored edges no longer makes every partial frame of its window a full one. A filter whose stages
  each read one pixel adds nothing to the damage, and damage that meets a tiled blur takes what the clips
  above it show.
