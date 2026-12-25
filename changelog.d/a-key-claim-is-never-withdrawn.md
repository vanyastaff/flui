### Removed

- **`flui-view`**: `ElementOwner::forget_global_key_reservation`. A child that leaves the tree in
  the frame it was declared in needs no call: `BuildOwner::finalize_tree` passes over an element
  that is gone.

### Fixed

- **`flui-view`**: two lazy lists that hold one `GlobalKey` are reported to
  `BuildOwner::take_global_key_diagnostics` once in a frame. From the second frame on there were two
  reports, one for the claims and one for the element taken.
- **`flui-view`**: an item under a `GlobalKey` that moves from one lazy list to another in one frame
  is no longer reported as a duplicate where the list that gains it is served first.
