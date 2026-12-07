### Added

- **`flui-rendering`**: `Virtualizer::splice(at, removed, inserted, anchor)` replaces `removed`
  items from `at` with `inserted` unmeasured ones in `O(log n)` plus the runs it removes, the
  mid-list edit [ADR-0003](/docs/adr/ADR-0003-virtualization-core-and-reentrant-build.md)
  decided. Every other item keeps its measured extent. The caller passes its anchor, as it does
  to `set_measured`, and gets back a `SplicedAnchor`: the anchor moved with its item, and the
  change of the anchored position as an `AnchorCorrection`, measured from the extents the edit
  inserted and removed above it, so an edit that moves nothing returns none. An anchor inside
  the removed range lands on the leading edge of the item at the edit. The correction is owed by
  the scroll offset the anchor was observed at, so a sliver applies it before its next layout
  queries, never summed with the corrections that layout measures. An endless list stays
  endless: what an insert pushes past `usize::MAX` falls off the far end. An `at` past the end
  is refused with `SpliceOutOfRangeError` and changes nothing.
- **`flui-rendering`**: `Virtualizer::extent_of(index)` returns the `ItemExtent` an item holds,
  exactly as `set_measured` stored it, where the difference of two offsets carries their sums'
  rounding.

### Changed

- **`flui-rendering`**: `Virtualizer::set_measured` with an index past the end changes nothing
  and returns `None` in every build; a debug build no longer panics on it.

### Fixed

- **`flui-rendering`**: the `virtualization` module documentation no longer says a mid-list
  insert or delete goes through `Virtualizer::set_count`, which only appends or truncates.
