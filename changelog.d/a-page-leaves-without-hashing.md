### Added

- **`flui-foundation`**: `SlotSet` collects from an iterator of keys.

### Changed

- **`flui-view`**: one ledger in the build owner holds which element reads which inherited value, in
  place of a hash map in each provider and an index beside them. A read costs 48 bytes for each
  provider an element reads, and neither a mount nor a removal hashes it.
  `InheritedElementAccess` keeps `provided_types` and `provided`: `dependent_count` and the methods
  that recorded a dependent are gone, as are `ElementBase::as_inherited_mut` and `DependentEntry`.
- **`flui-rendering`**: removing a subtree hashes none of its nodes: one set over tree ids answers
  which nodes leave, and each table of the pipeline is walked or looked up, whichever costs less.
- **`flui-rendering`**: `PipelineCell::with_teardown` borrows its members as a slice instead of
  taking a `Vec` and handing it back.
- **`flui-rendering`**, **`flui-view`**: a memory-pressure notice also frees the room the largest
  removal and the largest page of reads grew.
