### Added

- **`flui-view`**: `FrameBuildReport::builds_uncompared` and `BuildTotals::builds_uncompared` count
  the rebuilds no comparison could skip, and a debug build warns, once per view type, after a
  build pass with 64 or more of them, naming the view and the field that blocked its comparison
  (ADR-0454).

### Changed

- **`flui-view`**: `View::should_skip_rebuild(&self, prev) -> bool` is now
  `View::compare(&self, held) -> ViewComparison` (`Same`, `Differs`,
  `Uncompared { field }`). A hand-written override answers `Same` or `Differs` where it compared
  values (`ViewComparison::of_equal(..)` for a `bool`), and `Uncompared` with the field's name
  where nothing could compare, such as a new closure (ADR-0454).
- **`flui-view`**: a `LayoutBuilder` or `SliverLayoutBuilder` offered a new builder closure
  answers `Uncompared { field: Some("builder") }`, so its rebuilds count in `builds_uncompared`.
