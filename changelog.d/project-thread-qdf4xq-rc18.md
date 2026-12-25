### Added

- **`flui-widgets`**: `Image::invert_colors` inverts the image's colours after its
  `color` tint and before its `opacity`, the order Flutter applies a colour filter and
  `invertColors` in; `RenderImage::set_invert_colors` is the render object's setter.
- **`flui-painting`**: `ColorFilter::ModeThenMatrix` (`ColorFilter::mode_then_matrix`) blends a
  colour and then applies a colour matrix to the result, in one pass; the engine draws it on an
  image and as a filter layer.
  `ColorFilter` stays exhaustive, so a `match` over it takes an arm for the new variant.
