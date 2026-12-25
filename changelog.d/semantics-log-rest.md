### Added

- `flui-semantics`: `RefusedEdit` and `SemanticsDiagnostic::RefusedEdit`: an edit the semantics tree
  refuses is reported as an error by the frame driver.
- `flui-semantics`: `SemanticsDiagnostic::UnlabelledCustomAction` names the node a custom action was
  added to without its label.

### Changed

- `flui-testing`: a frame whose semantics refuse an edit, or offer a custom action without a label,
  fails like one that leaves an attribute unpublished.
- `flui-semantics`: a configuration that only adds a custom action without its label counts as
  annotated, so it forms the node the report names instead of being passed over.

### Fixed

- `flui-semantics`: `SemanticsConfiguration::add_action(CustomAction, _)` and the edits a
  `SemanticsTree` refuses no longer log while the pipeline is borrowed, where a `tracing` subscriber
  that read the window found it busy.
- `flui-semantics`: a disposed `SemanticsOwner` that is used again reports a defect of its new tree
  even when the last tree had the same one, and nothing of the last tree.
