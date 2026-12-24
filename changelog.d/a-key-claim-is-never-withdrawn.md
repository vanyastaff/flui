### Removed

- **`flui-view`**: `ElementOwner::forget_global_key_reservation`. A child that leaves the tree in
  the frame it was declared in needs no call: `BuildOwner::finalize_tree` passes over an element
  that is gone.

### Fixed

- **`flui-view`**: two lazy lists that hold one `GlobalKey` are reported to
  `BuildOwner::take_global_key_diagnostics` once in a frame, not once for each time they took the
  element from each other.
