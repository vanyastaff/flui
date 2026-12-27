### Fixed

- `ScrollPosition::set_dimension_policy` in `flui-rendering` now refuses a
  `DimensionChangePolicy::KeepFractionalPage` whose `viewport_fraction` is
  zero, negative, NaN or infinite, or whose `initial_page` is NaN or
  infinite, with a warning, and keeps the policy it had. Before, a release
  build took it and the next viewport resize turned the scroll offset into
  NaN. `set_cached_page_while_collapsed` likewise refuses a page that isn't
  finite. `PageController` was not affected: it only passes a checked
  fraction and a whole page number.
