### Added

- **`flui-painting`**: `styling::ColorRamp` holds the colours of a gradient: one or more, each at a
  place, with the `GradientColorSpace` and the `GradientAlpha` they blend in
  ([ADR-0098](/docs/adr/ADR-0098-owned-f64-geometry-values.md) §7). Every gradient constructor takes
  one or what converts to it, an array of colours or of `(place, colour)` pairs; colours counted at
  run time go through `ColorRamp::try_even` or `ColorRamp::try_new`. `ColorRamp::color_at` answers
  the colour at a place.
- **`flui-painting`**: the gradient of a `BoxDecoration`, a `ShapeDecoration` or a text blends in
  linear sRGB or in sRGB by `ColorRamp::in_color_space`, as a `Shader` could, and
  `ColorRamp::in_alpha` chooses straight alpha.

### Changed

- **`flui-painting`**: a gradient blends in Oklab with premultiplied alpha unless its ramp says
  otherwise, as CSS Color 4 does for modern colour syntax: the middle of two hues is no longer dark,
  and a colour that fades to transparent keeps its hue. A `Skeleton`'s shimmer blends so too. A
  design that means the old blend asks for it with
  `.in_color_space(GradientColorSpace::Srgb).in_alpha(GradientAlpha::Straight)`.
- **`flui-painting`**: places out of order or not a number are put in order as CSS Images 4 puts
  them, where the draw was refused.
- **`flui-painting`**: `LinearGradient`, `RadialGradient` and `SweepGradient` hold a `ramp` in place
  of `colors` and `stops`, in what they serialize too, and `Gradient::ramp` answers it in place of
  `Gradient::colors` and `Gradient::stops`; their constructors take it last, and the tile mode, the
  focal circle and the sweep's angles are builder methods (`tile_mode`, `focal`, `focal_radius`,
  `angles`). `GradientColorSpace` moved from `paint` to `styling`.

### Removed

- **`flui-painting`**: `Shader::InColorSpace` with `with_color_space` and `unwrap_color_space`,
  `Shader::color_count`, `LinearGradient::simple`, `RadialGradient::circular`,
  `Color::lerp_multi_stop`, `GradientTransform` and `GradientRotation`: a `ColorRamp` states the
  space.

### Fixed

- **`flui-engine`**: a gradient whose last two colours stand at its end shows the last one past it,
  where it went on in the one before.
- **`flui-engine`**: an Oklab blend of two sRGB colours stays in sRGB on a wide-gamut window, as
  `Color::lerp` keeps it: the middle of blue and green had less than no red.
