### Changed

- **`flui-rendering`**: `PipelineOwner::insert_child_render_object` takes a render object of either
  protocol and queues the parent only: a new child is reached by its parent's layout and paint, so
  it has no entry of its own in either queue. An insertion whose `attach` panics removes the child
  before the panic goes on, as `insert` does; before, the child stayed in the tree with an id
  nobody held.
- **`flui-view`**: a render element puts its render object into the render tree under its parent in
  one operation, where it inserted a node with no parent and adopted it afterwards. Mounting a page
  of `n` render objects queues the page's parent instead of `n` layout, compositing and paint roots.

### Removed

- **`flui-rendering`**: `PipelineOwner::adopt_render_child` (`set_render_children` moves a node, and
  marks the same work), `PipelineOwner::insert_sliver_child_render_object`
  (`insert_child_render_object` takes both protocols), `RenderNode::new_box_at_depth`,
  `RenderNode::new_sliver_at_depth` and `RenderEntry::with_depth` (a node takes its depth from the
  parent it enters under).
