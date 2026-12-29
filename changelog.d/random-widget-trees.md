### Fixed

- **`flui-view`**: a widget with a `GlobalKey` keeps its state in three moves that lost it or failed: under a `LayoutBuilder` or into a lazy list from a place the same frame removes; out of a widget that leaves the tree in the same frame, which panicked; and out of a keyed widget that itself moves in that frame ([ADR-0050](/docs/adr/ADR-0050-global-key-identity-and-frame-reservations.md)).
- **`flui-rendering`**: a render object that keeps its layout through a change of constraints records the new ones, so the inspector shows them and `Tester::recompute` finds no difference.

### Added

- **`flui-rendering`**: `PipelineOwner::split_detached_render_subtrees` takes part of a detached batch as a batch of its own.
