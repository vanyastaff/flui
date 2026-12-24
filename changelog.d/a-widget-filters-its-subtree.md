### Added

- **`flui-widgets`**: `ColorFiltered` recolours what its child paints and `ImageFiltered` filters it as one
  image: a blur, a morphology, a colour table, a program or a chain of them. A new filter is drawn
  without a paint of the child, except where it reaches otherwise than the one before it: a blur, a
  dilation or an erosion that crosses a step of its
  reach, or a filter of another kind. A filter that changes no pixel costs no offscreen pass
  ([ADR-0447](/docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).
- **`flui-objects`**: `RenderColorFiltered` and `RenderImageFiltered`.
- **`flui-rendering`**: `PaintEffects::with_filter` and `PaintFilter`: a render object states a filter over
  all it paints, inside its clip and outside its transform.
- **`flui-painting`**: `ColorFilter::is_identity` and `ImageFilter::is_identity` say whether a filter leaves
  every pixel as it was, and `LocalReach::step` answers a `ReachStep`, a bound that holds under any turn.
- **`flui-layer`**: `Layer::effect_reach` says how far a layer shows the ink drawn inside it, as an
  `EffectReach`.

### Changed

- **`flui-layer`**: `Layer::ColorFilter` and `Layer::ImageFilter` hold their layer itself and not an `Arc` of
  it. `ColorFilterLayer` and `ImageFilterLayer` share their filter, and take it as a value or
  an `Arc`. `ColorFilterLayer` is no longer `Copy`, and its `new` and `color_filter` are no longer `const`.
- **`flui-painting`**: `ImageFilter::try_translated` returns a `Cow`, borrowed where the filter has no
  transform stage to move.

### Removed

- **`flui-layer`**: `ColorFilterLayer::is_identity`; ask its filter, `layer.color_filter().is_identity()`.

### Fixed

- **`flui-engine`**: an image filter layer whose filter changes no pixel opens no offscreen group.
- **`flui-rendering`**: a repaint boundary whose drawing grew in the same frame as a boundary above it had
  to be painted again is placed by its new reach; the part that grew could stay out of the frame until
  something else painted it.
