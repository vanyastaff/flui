### Added

- `Frame::capture` holds the `Semantics` record while the window's semantics are on: each
  semantics node's depth, configuration, transform and rect, printed by
  `flui_rendering::testing::seam::semantics`. `Tester::recompute` names a semantics result that
  outlived its input there.
- `SemanticsConfiguration` and `SemanticsNode` implement `Inspect`, and `SemanticsTree`
  implements `InspectTree`.
- `RenderUnmarked::labeled`: a box announced by a label it reads without a semantics mark.

### Changed

- `RenderSemanticsAnnotations` describes the configuration it annotates (role, names, states,
  actions), so the inspector and the `Configuration` record see a `Semantics` widget's label.
  Its `scopes_route` and `names_route` fields are now optional, absent where not annotated.
