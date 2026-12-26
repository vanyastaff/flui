### Added

- `SliverTableController::reveal` scrolls the enclosing scroll view to a row of a `SliverTable` by its index, built or not, clear of the header and of pinned slivers, and leaves the focus where it is. `RevealAlignment` says where the row goes, and `RevealRowError` why the page did not move.
- `SliverTable::focusable`: the rows are one Tab stop, and the arrow keys, Page Up and Down, Home and End move between them, those that are not built included.

### Fixed

- A focus reveal no longer counts a pinned header that a `SliverMainAxisGroup` before the center of its scroll view lays out behind the focused widget, and counts one in front of it.
- A focused widget that a scroll view with `shrink_wrap` reveals is no longer left under the slivers pinned at its top.
