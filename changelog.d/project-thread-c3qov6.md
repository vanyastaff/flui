### Changed

- **`flui-painting`**: `PathMeasure::position_and_tangent_at` looks its point up in a table of the
  curve instead of solving for it, about 3.5 times faster on a path of cubics; building the measure
  costs more, so keep one across the frames of an animation.

### Fixed

- **`flui-painting`**: the tangent `PathMeasure` gives where a cubic's control point stands on its
  end is exact, no longer the direction a ten-thousandth of the curve away.
