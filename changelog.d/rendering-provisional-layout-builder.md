### Added

- `flui-rendering`: `ProvisionalProbe` and `note_provisional_layout` / `descendant_layout_provisional` on `BoxLayoutContext` and `SliverLayoutContext` let a layout builder mark a pass provisional while its child build is pending in the same frame's fixpoint.

### Fixed

- `flui-objects`: `RenderLayoutBuilder` and `RenderSliverLayoutBuilder` mark passes with a pending build provisional, and `RenderViewport` / `RenderShrinkWrappingViewport` withhold publishing scroll dimensions during provisional passes so `ScrollController::with_initial_scroll_offset` is preserved on the first frame.

