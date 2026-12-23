### Changed

- **`flui-view`**: `RenderView::create_render_object` runs in the element's first build instead of
  its mount, and no `update_render_object` follows it there. It answers a render object configured in
  full: `RenderObjectContext::depend_on` resolves in it, and an application's `RenderView` that left
  a property to the first update sets it at creation. A `StatefulRenderView` follows the same rule:
  its `create_render_object` runs after `create_state` and `init_state` and takes the state beside
  the context, and the state's `update_render_object` runs from the second build on
  ([ADR-0494](/docs/adr/ADR-0494-an-element-s-first-build-creates-its-render-object-configured-in-full.md)).
- **`flui-view`**: an application's error view stands under a component of the framework, so the
  element in the failed place is that component's and its child is the error view.
- **`flui-view`**: `ElementOwner::unregister_global_key` takes the element that leaves the key and
  gives the key back to the live element it was taken from, if there is one.

### Removed

- **`flui-view`**: what an element kept of its place in the render tree, which its first build reads
  from the element tree: `ElementBase::{child_render_id, set_parent_render_id, child_sliver_slot,
  set_sliver_slot, sliver_slot}` and `ElementCore::{set_parent_render_id, child_parent_render_id,
  sliver_slot, set_sliver_slot, parent_render_id}`.
- **`flui-view`**: `ErrorView::build_error_view`, which nothing outside the crate called.

### Fixed

- **`flui-view`**: an application's error view that fails, as it mounts, as it is built or later,
  leaves its place empty, and the parent mounts the child it declares there again, also in a lazy
  list. The drain that met such an error view, or a lazy list in it whose item panics, replaced it
  with a new one without end.
- **`flui-view`**: a build that a panic stops keeps the children it had: their state survives into the
  next build, a child under a `GlobalKey` that the stopped build mounted is no duplicate there, and a
  lazy list goes on with the residents it did not refresh.
- **`flui-view`**: a value of a signal that panics when dropped no longer keeps its element in the
  tree, and a `GlobalKey` that a failed child took from an element of another type goes back to it.
- **`flui-view`**: a host's wake that panics after a build or a lazy list's service already failed no
  longer replaces the first failure, nor keeps the other lazy lists of the frame from their layout,
  nor leaves a child under a `GlobalKey` in the tree with no parent as the child leaves its place.
- **`flui-view`**: a child that was mounted and not yet built when an ancestor under a `GlobalKey` left
  the tree is built when the ancestor comes back.
- **`flui-view`**: a child whose render object the place gives no parent data stays in the tree with
  its key and its state, owns no render object, and creates another in its next build. It stayed
  outside every child list, and the next build of its parent panicked on a duplicate key.
