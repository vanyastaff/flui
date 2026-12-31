### Changed

- `flui_testing::gesture_alternatives::GestureAlternativesCheck::new` takes the window of the
  subject as a `scenario::WindowSpec` and the gesture as an `ActionSequence` (`Gesture::build`)
  in place of `BoxConstraints` and a `PointerScript`: each path of the check runs over a
  `scenario::Tester`.

### Added

- `flui::testing::scenario`: `TestPlatform::accessibility_nodes_named_by` answers the published
  nodes a `SemanticsAnchor` names.
