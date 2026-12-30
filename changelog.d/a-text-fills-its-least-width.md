### Added

- **`flui-rendering`**: `testing::strategy`, behind the feature `strategy`: `bounded_constraints` draws box constraints
  within a size for a `proptest` property.

### Fixed

- **`flui-painting`**: a text narrower than the least width it is given, a long one in blocks included, is exactly
  that wide. It took the width the shaper had rounded to, so a laid-out text could differ from its dry size in the
  fifth decimal.
