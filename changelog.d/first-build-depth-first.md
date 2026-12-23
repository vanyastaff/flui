### Changed

- **`flui-view`**: the first build of a subtree goes depth first. An element built for the first time
  has each child mounted and built with everything below it before the next child mounts, where the
  dirty queue built a mount level by level. `create_state` and `init_state` of two sibling
  subtrees therefore no longer interleave: a parent's still run before its children's, and all of
  the earlier sibling's subtree before the later sibling. Rebuilds keep the order of the queue.
  Switching to a page of 300 rows runs 8 % fewer instructions, and back to one with 28 elements a
  row 13 % fewer. The dirty queue no longer grows with a mount.
