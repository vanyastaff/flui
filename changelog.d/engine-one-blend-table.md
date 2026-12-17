### Fixed

- **`flui-engine`**: a `ColorFilter::Mode` with `BlendMode::Modulate` over a floating-point
  target wrote its product unclamped, so a destination above 1.0 left the filtered layer above
  1.0 where every other mode of the filter clamps to the unit range. It now clamps like the
  others.
