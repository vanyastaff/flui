### Added

- **`flui-protocol`**: `audit.screen` has the rule `off_centre`: the label of a control stands a
  little above or below the middle of the box drawn around it, as a text in a fixed height that does not
  centre it. The finding says how far and by whose doing. Every `Tester` test ends with it; a test that
  shows such a label on purpose says so with `expect_finding`. Protocol 0.93.
- **`flui-testing`**: `Tester::expect_centred` and `Tester::expect_even_gaps`: they fail with the distance,
  the render object that made it and its line.
- **`flui-protocol`**: `LayoutReading::lines`, a reading of `layout.explain` as text, with
  `RelativePlacement::is_centred` and `Spacing::is_even`.
- **`flui-rendering`**: `PipelineOwner::labels_off_centre`, the rule over the last frame.
- **`flui-semantics`**: `SemanticsOwner::pressed_controls`, the controls a press operates.

### Fixed

- **`flui-widgets`**: the arrow of a page button in a toolbar taller than its text stands in the middle.
