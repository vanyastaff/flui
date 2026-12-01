### Added

- **`flui-rendering`**: `Virtualizer::splice(at, removed, inserted)` replaces `removed` items
  from `at` with `inserted` unmeasured ones in `O(log n)` plus the runs it removes, the mid-list
  edit [ADR-0003](/docs/adr/ADR-0003-virtualization-core-and-reentrant-build.md) decided. Every
  other item keeps its measured extent; the anchor moves with its item and the change of its
  offset comes back as an `AnchorCorrection`, the value `set_measured` returns for a re-measure
  above the anchor. An anchor inside the removed range lands on the edit. An endless list stays
  endless: what an insert pushes past `usize::MAX` falls off the far end.
- **`flui-rendering`**: `Virtualizer::extent_of(index)` returns the `ItemExtent` an item holds,
  exactly as `set_measured` stored it, where the difference of two offsets carries their sums'
  rounding.

### Fixed

- **`flui-rendering`**: the `virtualization` module documentation no longer says a mid-list
  insert or delete goes through `Virtualizer::set_count`, which only appends or truncates.
