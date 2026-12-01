### Added

- `Frame::capture` holds the `Semantics` record while the window's semantics are on: each
  semantics node's depth, configuration (role, names, states, live region, set position, scroll
  position, actions and custom actions), transform and rect, printed by
  `flui_rendering::testing::seam::semantics`. `Tester::recompute` names a semantics result that
  outlived its input there.
- `SemanticsConfiguration` and `SemanticsNode` implement `Inspect`, and `SemanticsTree`
  implements `InspectTree`.
- `RenderUnmarked::labeled`: a box announced by a label it reads without a semantics mark.

### Changed

- `RenderSemanticsAnnotations` and `RenderSliverSemanticsAnnotations` describe the configuration
  they annotate, and `RenderInteractive` its semantics part's, so the inspector and the
  `Configuration` record see a `Semantics` widget's label. `RenderSemanticsAnnotations` also
  describes the labels of the gated custom actions it adds, `RenderSliverSemanticsAnnotations`
  whether it excludes its descendants, and `RenderMergeSemantics` its identifier.
- The `scopes_route` and `names_route` inspect fields of `RenderSemanticsAnnotations` now come
  from its configuration's description: none unless the configuration sets them, where they
  were `false`.
