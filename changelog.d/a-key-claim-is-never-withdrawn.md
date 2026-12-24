### Removed

- **`flui-view`**: `ElementOwner::forget_global_key_reservation`. A child that leaves the tree in
  the frame it was declared in needs no call: `BuildOwner::finalize_tree` passes over an element
  that is gone.
