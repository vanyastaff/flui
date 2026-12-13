### Fixed

- Added `SingleChildLayoutDelegate::dry_position_for_child` and routed `RenderCustomSingleChildLayoutBox::compute_dry_baseline` through it, so `AnchoredLayout` and `WatchedLayout` compute dry baseline positions without mutating `PlacementMemory` or `ToolbarPlacementWatch`.
