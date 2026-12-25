### Added

- **`flui-foundation`**: `Radius::is_finite`, `RRect::is_finite` and `RSuperellipse::is_finite`.

### Fixed

- **`flui-rendering`**: the contrast audit takes what a rounded fill or clip covers from the corners it is drawn
  with, so a text over a box with a corner of one zero radius, or with radii longer than its sides, is checked.
