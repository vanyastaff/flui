### Added

- `RenderSliverVariedExtentList` in `flui-objects`: a lazy list whose items take the main-axis
  extent an `ItemExtentDelegate` answers for their index and the list's `ItemExtentDimensions`
  (the viewport's main-axis extent and the cross-axis extent, never the scroll offset). Each
  answer is asked once per item between two invalidations, stored, and the child is laid out
  tight at exactly that extent. A count of at most `EAGER_EXTENT_LIMIT` (10,000) asks every
  item in one layout, so its scroll extent is exact from the first frame; a larger or endless
  (`usize::MAX`) count asks its window and estimates the rest. An answer that is not finite or
  is negative fails the list's layout. A row whose answer is zero takes no room and is never
  built. A change of answers keeps the point of the list the viewport shows, across a refused
  answer, a panicking delegate or a viewport pass stopped by a failed sibling.
- `SliverVariedExtentList` in `flui-view` (the lazy adaptor alias) and in `flui-widgets` (a view
  with `builder` and `semantics_label`), and `ListView::varied_extent(item_count, extents,
  builder)`. An `ItemCount::Unknown` count is probed to a finite count in the list's first build,
  and only an endless builder is windowed. A focusable `ListView::varied_extent` reaches an unbuilt row at
  the offset the list's index holds for it.

### Fixed

- `RenderSliverList` lays a pinned row out, and places a child that slides into place, at the
  extent its offset index stores for it, where it took the difference of two offsets, which
  is not the stored extent when the offsets do not subtract back to it in binary.
