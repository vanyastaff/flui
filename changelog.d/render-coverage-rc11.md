### Added

- `SliverFloatingHeader` in `flui-widgets`: a sliver header at its child's extent that scrolls
  away with the content and returns, by the distance scrolled, as soon as the content scrolls
  back, below a preceding pinned sliver too. When a user scroll ends with it partly shown it
  snaps open if more than half shows and hides otherwise; a new scroll stops the snap.
  `.snap_mode(FloatingHeaderSnapMode::Scroll)` makes the returning header push the content after
  it instead of painting over it. Its child reads `HeaderFrame::of(ctx)`: a minimum of zero, the
  child's extent and whether content is scrolled under it. Its render object is
  `RenderSliverFloatingHeader` in `flui-objects`.

### Changed

- A scrollable that takes the remainder of a nested scrollable's user scroll now marks its
  position as scrolling, in the user's direction, until the scroll ends: its activity listeners
  (a floating header's return and snap, a scroll listener) hear the remainder as they hear a
  drag of the scrollable itself.
- `SnapCommand`, `SnapAction` and `FloatingHeaderSnapConfiguration` in `flui-objects` are shared
  by the floating persistent headers and `RenderSliverFloatingHeader`; their paths from
  `flui_objects` are unchanged. A settle of `RenderSliverFloatingHeader` snaps by how much of
  the header shows, where the floating persistent headers snap by the direction of the scroll
  that ended.

### Fixed

- A floating header above a box holding a scrollable list stayed hidden when a drag toward the
  start on the list, at the list's start, scrolled the outer view back: the outer position
  reported no user direction for a nested scroll's remainder.
