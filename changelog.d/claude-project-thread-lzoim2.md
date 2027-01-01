### Changed

- **`flui-view`**: `ElementNode::registered_global_key` is `ElementTree::registered_global_key(id)`. The
  tree keeps the global keys beside its slots, so an element without one pays no room for it: 8 bytes an
  element.
- **`flui-objects`**: a `RenderContainer` takes 72 bytes less. It computes the area its aligned child is
  hit in and no longer keeps it.

### Removed

- **`flui-view`**: `ElementNode::registered_global_key_hash`. Call
  `tree.registered_global_key(id).map(ViewKey::key_hash)`.
- **`flui-rendering`**: `Laid::place_in` and `LaidOutNode::child_area`. A box that bounds the hits of its child
  by an area computes it from its size, or leaves it with `#[keeps(..)]` and reads it by `LaidOutNode::kept`.
