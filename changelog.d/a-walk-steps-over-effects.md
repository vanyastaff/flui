### Added

- **`flui-foundation`**: `Matrix4::flattened` is the matrix as it maps the plane, with no depth: what
  one transform layer draws through, so that a chain of layers is the product of their flattened
  matrices.
- **`flui-layer`**: `SubtreeCull::missed` answers how many entries a walk can step over from an
  address: a chunk, a slot with its child's subtree, an effect with everything under it, and the
  siblings after it. `BoundaryContent::scope_end` gives where an entry with everything under it ends.

### Changed

- **`flui-engine`**: a partial frame's walk steps over an effect with everything under it where none
  of it can land in the damage, and over many such effects a block at a time. A list whose every row
  stands under a transform, a clip or an opacity of its own is walked in a number of tests that grows
  with the logarithm of its length.

### Fixed

- **`flui-layer`**: a subtree under two transforms that each turn it out of the plane (a flipped
  card in a tilted panel) is damaged and redrawn where it is drawn. Its place was read from the
  product of the two matrices, which the renderer flattens one after another, so a change in it
  could leave stale pixels.
- **`flui-layer`**: a follower (a menu, a tooltip, selection handles) whose leader stands under two
  such transforms stands where the leader is drawn, and `SceneVersion::leader_origin` and
  `leader_placement` answer that place. They read the product of the matrices too.
- **`flui-layer`**: a moving transform that also moves its subtree out of the plane
  (`TransformLayer::moving` over a translation with a `z`) damages the pixel the renderer carries it
  by.
- **`flui-layer`**: a changed layer over an anti-aliased clip that a transform turns or shears damages
  the pixels beside the corner of what the clip shows, where both are still seen.

### Removed

- **`flui-layer`**: `SubtreeCull::meets` and `SubtreeCull::chunks_missed`, both answered by
  `SubtreeCull::missed`.
- **`flui-layer`**: `SubtreeCullScratch::new`; `SubtreeCullScratch::default` makes one.
