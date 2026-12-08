### Added

- **`flui-widgets`**: sticky rows on the lazy lists. `ListView::builder` and
  `ListView::varied_extent`, `SliverList` and `SliverVariedExtentList` take
  `.sticky_rows(StickyRows)`, which names the indices that head a section: the header of the first
  visible row is painted and hit at the leading edge over the rows until the next header pushes it
  off, stays built however far its own row has left the band, is read before its section's rows,
  and its extent is the list's scroll obstruction. A focusable `ListView::varied_extent` list
  reaches a row below the stuck header. `StickyRows::try_new` refuses indices that do not rise
  (`StickyRowsError`).
- **`flui-objects`**: `StickyRows` and `StickyRowsError`; `set_sticky_rows` and
  `kept_outside_band` on `RenderSliverList` and `RenderSliverVariedExtentList`, and
  `RenderSliverVariedExtentList::reveal_offset`, the offset that brings a row to the leading edge
  below its section's stuck header.
- **`flui-view`**: `LazyMultiBoxRender::kept_outside_band`, the one index outside its band a
  lazy render object asks its element to keep built; `ListConfig::sticky_rows`,
  `element::SliverList::sticky_rows`, `element::SliverVariedExtentList::sticky_rows` and
  `VariedExtentConfig`, the configuration of `RenderSliverVariedExtentList`.

### Changed

- **`flui-view`**: `ListConfig` is `Clone` and no longer `Copy`, since it carries the list's
  sticky rows, and `RenderSliverVariedExtentList`'s `LazyMultiBoxRender::Config` is
  `VariedExtentConfig` (its delegate and its sticky rows) in place of the bare
  `Rc<dyn ItemExtentDelegate>`.
