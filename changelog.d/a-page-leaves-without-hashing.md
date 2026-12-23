### Added

- **`flui-foundation`**: `SlotSet` collects from an iterator of keys.

### Changed

- **`flui-view`**: one ledger in the build owner holds which element reads which inherited value, in
  place of a list in each provider and an index beside them. A read takes 48 bytes for each provider
  an element reads, and beginning or ending one costs at most one lookup, of its provider, however
  many readers that provider has. `InheritedElementAccess` keeps `provided_types` and `provided`:
  the methods that recorded a dependent are gone, as are `dependent_count`,
  `ElementBase::as_inherited_mut` and `DependentEntry`. A test reads the dependents of a provider
  with `BuildOwner::inherited_dependents`, under the `testing` feature.
- **`flui-rendering`**: the nodes of a removed subtree are one set over tree ids in place of a hash
  set, and each table of the pipeline drops its records of them by the cheaper of a walk over the
  table and a lookup for each node.
- **`flui-rendering`**: `PipelineCell::with_teardown` borrows its members as a slice instead of
  taking a `Vec` and handing it back.
- **`flui-rendering`**, **`flui-view`**: a memory-pressure notice also frees the room the largest
  removal and the largest page of reads grew.
