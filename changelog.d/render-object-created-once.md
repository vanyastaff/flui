### Changed

- **`flui-view`**: `RenderView::create_render_object` runs in the element's first build instead of
  its mount, and no `update_render_object` follows it there. It answers a render object configured in
  full: `RenderObjectContext::depend_on` resolves in it, and an application's `RenderView` that left
  a property to the first update sets it at creation. A `StatefulRenderView` follows the same rule:
  its `create_render_object` runs after `create_state` and `init_state` and takes the state beside
  the context, and the state's `update_render_object` runs from the second build on (ADR-0492).

### Fixed

- **`flui-view`**: an error view that fails as it is built leaves its place empty, and the parent
  mounts the child it declares there again, also in a lazy list. The drain that met such an error
  view replaced it with a new one without end.
- **`flui-view`**: a build that a panic stops keeps the children it had: their state survives into the
  next build, a child under a `GlobalKey` that the stopped build mounted is no duplicate there, and a
  lazy list goes on with the residents it did not refresh.
- **`flui-view`**: a value of a signal that panics when dropped no longer keeps its element in the
  tree, and a `GlobalKey` that a failed child took from an element of another type goes back to it.
