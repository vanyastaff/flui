### Added

- **`flui-rendering`**: `testing::strategy`, behind the feature `strategy`: `bounded_constraints` draws box constraints
  within a size for a `proptest` property.

### Fixed

- **`flui-painting`**: a text narrower than the least width it is given is exactly that wide. It took the width the
  shaper had rounded to, so a laid-out text could differ from its dry size in the fifth decimal.
- **`flui-objects`**: an item that `RenderToolbarItems` has no room for no longer reports the place it had when it was
  last shown.
