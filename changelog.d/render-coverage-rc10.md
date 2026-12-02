### Added

- `PinnedHeaderSliver` in `flui-widgets`: a sliver header that stays at the viewport's leading
  edge once reached, at its child's extent, which is also the scroll obstruction it reports.
  Its render object is `RenderPinnedHeaderSliver` in `flui-objects`.
- `SliverResizingHeader` in `flui-widgets`: a pinned header that shrinks from a maximum to a
  minimum extent as content scrolls under it. `.min_extent_prototype(..)` and
  `.max_extent_prototype(..)` take boxes that are laid out and never painted, hit or published;
  without a maximum prototype the maximum is the child's maximum intrinsic extent. The minimum
  is the scroll obstruction. Its render object is `RenderSliverResizingHeader`, configured by
  `HeaderPrototypes`; children that differ from its flags are a layout error that states both
  counts.
- `HeaderFrame::of(ctx)` in `flui-widgets`: the child of either header reads the header's
  minimum and maximum extent and whether content is scrolled under it, as a `HeaderLayout`, and
  is rebuilt in the frame after one in which a value changed. A scroll that changes none of
  them rebuilds nothing. `HeaderFrameRecord` in `flui-objects` is the record the header writes
  and the widget's wake reads.
