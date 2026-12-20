### Added

- **`flui-painting`**: `Shader::check_stops` states the rule a gradient's colours and stops follow
  (at least one colour, one stop per colour, none below any finite position before it) and
  `GradientStopsError` names how a gradient breaks it; `RefusedOps::gradients` counts the ops a
  list refused for it.

### Changed

- **`flui-painting`**: `Shader::InColorSpace` holds a `ColorSpaceGradient` (a single linear, radial
  or sweep gradient), so colour-space wrappers cannot nest or wrap non-gradient shaders.
- **`flui-painting`**: a draw whose gradient breaks its stops' rule is refused when it is recorded
  and counted, where the engine used to leave the whole list out for stops out of order and to
  place missing stops evenly; a gradient without colours is refused rather than filled with the
  paint's colour.
- **`flui-engine`**: a gradient draws at its paint's alpha, as an image shader and a fragment
  program do. A `BoxDecoration` gradient and a `Skeleton` shimmer paint over an opaque paint, so
  they draw as before.
- **`flui-engine`**: a shader mask admits a gradient by the rule a fill admits it by, so a sweep
  whose span collapses in `f32` or stops that do not match the colours fail the mask's frame with
  `UnsupportedMaskShader`.
