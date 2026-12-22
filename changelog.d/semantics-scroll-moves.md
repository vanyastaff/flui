### Added

- **`flui-semantics`**: `SemanticsNode::origin`, where a node's coordinate space lies in its
  parent's, and `SemanticsTree::window_origin`, `window_rect` and `window_reveal_rect`, which give
  a node's place in window coordinates
  ([ADR-0483](/docs/adr/ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)).
- **`flui-testing`**: `Frame::semantics_assembly` reads how many render nodes the last semantics
  pass described and how much of the last tree it kept.
  `HeadlessHost::set_semantics_full_walk_check` turns off the comparison of each pass with a full
  one, for a test that counts what a frame costs.
- **`flui-rendering`**: `ScrollPosition::invalidate_semantics_of` marks a render object whose semantics
  describe the position each time it changes, in layout too.

### Changed

- **`flui-rendering`**: while a window collects semantics, a frame pays for what changed in it. A
  pass keeps every subtree nothing changed in, so a scrolled frame describes the rows at the edges
  of the window and no longer the whole page, a slide or any other transform animation describes
  the moved node, and a list that scrolls no longer has the rest of the window described with it.
  A scrolled frame of a column of 200 rows of text takes 130 µs where it took 792, and of a lazy
  list 84 µs where it took 165.
- **`flui-semantics`**: `SemanticsNode::rect`, its reveal rect, hit rects and text runs are in the
  node's own coordinate space, and the AccessKit node carries the place of that space as its
  `transform`. A scroll changes the scrollable's node and the rows it brings in or out, so an
  adapter receives those alone.
- **`flui-semantics`**: an update that adds or removes nodes, or changes their order, carries the
  nodes that changed; it no longer publishes the whole tree again.

### Removed

- **`flui-semantics`**: `SemanticsNode::transform`, which nothing set.
- **`flui-testing`**: `A11yNode::bounds`. A node's bounds alone are not a place in the window: read
  `A11yTree::window_bounds`.
