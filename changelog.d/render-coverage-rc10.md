### Added

- `PinnedHeaderSliver` in `flui-widgets`: a sliver header that stays at the viewport's leading
  edge once reached, at its child's extent, which is also the scroll obstruction it reports.
  Its render object is `RenderPinnedHeaderSliver` in `flui-objects`.
- `SliverResizingHeader` in `flui-widgets`: a pinned header that shrinks from a maximum to a
  minimum extent as content scrolls under it. `.min_extent_prototype(..)` and
  `.max_extent_prototype(..)` take boxes that are laid out and never painted, hit, published or
  focused, whose tickers do not run; without a maximum prototype the maximum is the child's
  maximum intrinsic extent. The minimum is the scroll obstruction. Its render object is
  `RenderSliverResizingHeader`, configured by `HeaderPrototypes`; children that differ from its
  flags are a layout error that states the count the flags name and the count found, up to
  three.
- `HeaderFrame::of(ctx)` in `flui-widgets`: the child of either header, and a resizing header's
  prototypes, read the header's minimum and maximum extent and whether content is scrolled
  under it, as a `HeaderLayout`, and are rebuilt in the frame after one in which a value
  changed. A scroll that changes none of them rebuilds nothing. A header whose child or
  prototype failed its layout keeps the extents it last measured. `HeaderFrameRecord` in
  `flui-objects` is the record the header writes and the widget reads when its wake rebuilds
  it.

### Fixed

- `flui_foundation::panic::Obligation::take` no longer raises a flag it finds clear: a take
  that found nothing owed used to leave the obligation owed, so the next take ran a delivery
  for a change that never happened.
