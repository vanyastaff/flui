### Added

- `SliverTableController::reveal` scrolls the enclosing scroll view to a row of a `SliverTable` by its index, built or not, clear of the header and of pinned slivers, and leaves the focus where it is. `RevealAlignment` says where the row goes, and `RevealRowError` why a row could not be placed.
- `SliverTable::focusable`: the rows are one Tab stop, and the arrow keys, Page Up and Down, Home and End move between them, those that are not built included.

### Fixed

- A focus reveal no longer counts a pinned header that a `SliverMainAxisGroup` before the center of its scroll view lays out behind the focused widget, and counts one in front of it.
- A reveal no longer keeps a widget clear of a header that left with its own `SliverMainAxisGroup` or sticky list before the widget, so the second section of a page lands at its header and not one header lower.
- Arrow keys, Page Up and Down, Home and End in a focusable sliver before the center of its scroll view go to the rows the way they run on screen, and reach those that are not built.

### Changed

- `RenderViewport::max_scroll_obstruction_extent_before` is `RenderViewport::laid_out_before`, which names the slivers instead of adding up what they pin: a group pins nothing after its end.
- A focused widget that a scroll view with `shrink_wrap` reveals is no longer left under the slivers pinned at its top.
