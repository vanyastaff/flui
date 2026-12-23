### Added

- **`flui-rendering`**: `PipelineCell::insert` and `PipelineCell::insert_child_render_object` insert
  a render object through the shared cell. When the insertion panics, the refused render object is
  dropped once the cell is free again, so its destructor may read the pipeline.

### Changed

- **`flui-rendering`**: `PipelineOwner::insert_child_render_object` takes a render object of either
  protocol and gives the new child no layout, compositing or paint queue entry of its own: the work
  it marks on the parent reaches the child. With semantics on, each parent it adds a child to is
  still queued for semantics.
- **`flui-view`**: a render element puts its render object into the render tree under its parent in
  one operation, where it inserted a node with no parent and adopted it afterwards. Mounting a page
  of `n` render objects adds one entry to the layout queue instead of `n`, and none to the paint
  queue. The dashboard of 3 000 orders keeps 6.9 MB less once it settles, room those queues held
  for the mount.

### Removed

- **`flui-rendering`**: `PipelineOwner::adopt_render_child` (`set_render_children` moves a node, and
  marks the same work), `PipelineOwner::insert_sliver_child_render_object`
  (`insert_child_render_object` takes both protocols), `RenderNode::new_box_at_depth`,
  `RenderNode::new_sliver_at_depth` and `RenderEntry::with_depth` (a node takes its depth from the
  parent it enters under).

### Fixed

- **`flui-rendering`**: a child whose insertion unwinds leaves the tree before the panic goes on; it
  stayed under its parent with an id nobody held. In `PipelineOwner` a panic of its `attach` or of
  the host's visual-update callback unwinds the insertion, in `PipelineCell` one of its `attach`.
- **`flui-rendering`**: `remove_render_object` finishes when a render object's `detach`, its
  destructor or its parent data's cleanup panics: every node of the subtree is detached and leaves
  the tree, and the first panic is raised afterwards. It used to stop at the panic and leave the
  subtree in the tree, half detached.
- **`flui-rendering`**: `PipelineCell::with_batched_removals` closes its batch when the closure
  panics, so a parent that lost children lays out again; the batch stayed open until the next
  layout.
- **`flui-view`**: a render object that panics while its element unmounts, in `detach` or in its
  destructor, is one recovered `UnmountRenderObject` panic of that element, and the element leaves
  whole. The panic used to go through the unmount and leave the element in the tree with no render
  object behind its id.
