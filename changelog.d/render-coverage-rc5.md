### Added

- **`BlockSemantics`** (`flui-widgets`): hides the semantics of the siblings painted before its
  child, up to the nearest semantics boundary, through the sibling barrier of
  `Semantics::block_previous_siblings` (ADR-0226). Removing it publishes those siblings again
  under the ids they had.
- **`SliverVisibility`** (`flui-widgets`): shows, hides or replaces a sliver, with
  `Visibility`'s `maintain_state`, `maintain_animation`, `maintain_size`, `maintain_semantics`,
  `maintain_focusability` and `maintain_interactivity`. It is composed of `SliverOffstage`,
  `TickerMode`, `SliverOpacity`, `SliverIgnorePointer` and `ExcludeFocus`: a hidden retained
  sliver gives up the primary focus and leaves traversal, as a hidden `Visibility` child does. A
  hidden sliver is replaced by an empty `SliverToBoxAdapter` unless `replacement` names another.
