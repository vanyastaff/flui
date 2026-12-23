### Changed

- **`flui-rendering`**: `PipelineCell::insert` and `PipelineCell::insert_child_render_object` answer
  an `InsertedRenderObject`: the node's id and, beside it, the panic of the visual-update callback if
  it panicked. The object stays in the tree then, since the callback is the host's; a panic of the
  object's `attach` still takes it out. (#4299)
- **`flui-view`**: a panic of the host's wake as a render object is created goes on as the host's own.
  The view is no longer blamed for it, and the error view does not take its place. (#4299)

### Fixed

- **`flui-view`**: a render object whose creation or `attach` panicked leaves none of the handlers its
  view registered: they are withdrawn from the interaction lane, with what they captured. (#4299)
- **`flui-view`**: a `GlobalKey` that panics as a copy of it is dropped no longer stops the removal of
  a child, the start of a build, the service of a lazy list or the check for duplicate keys half way:
  the child leaves, the element stays queued, the list asks for its children again, and each
  duplicate of the frame is reported. A `tracing` subscriber that panics as a build or the service
  starts loses nothing either. A key that panics as it is compared, hashed or described, a subscriber
  told of a duplicate and the destructor of an element that left the tree hide no other duplicate; a
  report names a key that cannot describe itself `<a key that panicked>`. (#4325)
