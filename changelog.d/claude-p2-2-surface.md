### Added

- **`flui-widgets`**: `Scene3dView::surface(instance, size, child)` shows a live child on one mesh
  of the scene as its material's surface; a tap on that mesh enters the child where the mesh shows
  it, so a button drawn on a cube's face presses, and a tap elsewhere on the mesh still reaches
  `on_pick`, whose hit then carries its point on the child ([ADR-0438](/docs/adr/ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)).
- **`flui-objects`**: `RenderScene3dView` takes a child for each `SurfaceBinding` of its `surfaces`,
  laid out at the binding's size.
- **`flui-painting`**: `SurfaceContent::Layer(LayerSurface)`, `MeshSurfaceId` and
  `Scene3d::with_layer_surface` name a mesh surface recorded from a layer subtree.
- **`flui-layer`**: `Layer::MeshSurface(MeshSurfaceLayer)`, whose subtree the engine records into
  an offscreen the bound material samples; a repaint under it damages the scene view's box.
- **`flui-rendering`**: `PaintContext::with_mesh_surface` paints a subtree into a mesh surface.
