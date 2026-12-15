### Added

- **`flui-view`**: `FrameBuildReport::builds_uncompared` and `BuildTotals::builds_uncompared` count
  the rebuilds no comparison could skip, and a debug build warns, once per view type, after a
  build pass with 64 or more of them, naming the view and the field that blocked its comparison
  (ADR-0454).

### Changed

- **`flui-view`**: `View::should_skip_rebuild(&self, prev) -> bool` is now
  `View::compare(&self, held) -> ViewComparison` (`Same`, `Differs`,
  `Uncompared { field }`); a hand-written override returns `ViewComparison::of_equal(..)` where it
  returned a `bool` (ADR-0454).
