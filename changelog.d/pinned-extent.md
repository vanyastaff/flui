### Added

- **`flui-rendering`**: `SliverGeometry::pinned_extent` says how much of the viewport a sliver keeps covered once it has scrolled past, and `pinned_before_child` of `RenderBox`, `RenderSliver` and `RenderObject` says what a container keeps covered before a child. A sliver of an application that pins its content answers them, and a reveal stops short of it. `PipelineOwner::pinned_before` reads both.

### Changed

- **`flui-rendering`**: `SliverGeometry::with_max_scroll_obstruction` sets `pinned_extent` too. A sliver whose pinned children leave with it adds `with_pinned_extent(0.0)`, and one that rebuilds the geometry of a child passes on `child.pinned_extent`.
- **`flui-semantics`**: `SemanticsOwner::audit_target_size` takes `popup_of`, the popup an element stands on.
- **`flui-rendering`**: `PipelineOwner::popup_of` in place of `is_on_popup`: the render object at which the popup begins.

### Fixed

- **`flui-rendering`**: the target-size rule of the screen audit takes off the height of the headers pinned before a control, so one that a tall header never lets show whole is reported. A rect that is not finite and a node in no window have no revealed size.
- **`flui-semantics`**: a small control on a popup wholly past the window is judged.
- **`flui-objects`**: a pinned header in a `SliverPadding` stays over what follows, and a reveal stops short of it. One in a track of a `SliverCrossAxisGroup` leaves with the group, and a reveal no longer keeps its room.
