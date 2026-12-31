### Added

- **`flui-protocol`**, **`flui-semantics`**, **`flui-rendering`**: `audit.screen` has three rules more.
  `same_name`: a control read right after another of the same role, name and description. `covered`: a control
  the ones over it leave no room to press. `near_miss`: a neighbour a few pixels off an edge, a middle or a
  baseline two others share, with the widget that put it there. The end of every test runs them; a test that
  shows one on purpose says so with `Tester::expect_finding`.
- **`flui-rendering`**: `PipelineOwner::near_misses`, the rule over the last frame.

### Fixed

- **`flui-material`**: the page under an open `Drawer` is out of a screen reader's reach, as it is out of a
  pointer's.
