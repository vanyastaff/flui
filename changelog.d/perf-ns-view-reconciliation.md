### Changed

- Reduced per-frame build, reconciliation, and inherited lookup overhead in `flui-view`:
  - Borrowed `KeepAliveHolds` and `UnmountHooks` in `ElementOwner` and `BuildCapabilities` instead of cloning `Rc` handles on every element build.
  - Skipped the pre-build `FirstPanic::contain` guard in `BuildOwner::drain_build_scope` when no global-key reservations, reactive trail, or trace subscribers are active.
  - Added a Phase-1 positional match early return in `reconcile_children_by_id` and skipped `set_child_ids` when child order is unchanged.
  - Cached `TypeId` and `FieldSet` inline on `ProvidedValues` slots and tightened `InheritedScope` folding thresholds (`STRIDE = 2`, `CROWD = 16`).
