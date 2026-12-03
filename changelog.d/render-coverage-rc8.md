### Added

- `RenderSliverVariedExtentList` in `flui-objects`: a lazy list whose items take the main-axis
  extent an `ItemExtentDelegate` answers for their index and the list's `ItemExtentDimensions`
  (the viewport's main-axis extent and the cross-axis extent, never the scroll offset). Each
  answer is asked once per item between two invalidations, stored, and the child is laid out
  tight at exactly that extent. A count of at most `EAGER_EXTENT_LIMIT` (10,000) asks every
  item in one layout, so its scroll extent is exact from the first frame; a larger or endless
  (`usize::MAX`) count asks its window and estimates the rest. An answer that is not finite or
  is negative fails the list's layout.
- `SliverVariedExtentList` in `flui-view` (the lazy adaptor alias) and in `flui-widgets` (a view
  with `builder` and `semantics_label`), and `ListView::varied_extent(item_count, extents,
  builder)`. An `ItemCount::Unknown` count is probed to a finite count at mount, and only an
  endless builder is windowed. A focusable `ListView::varied_extent` reaches an unbuilt row at
  the offset the list's index holds for it.
