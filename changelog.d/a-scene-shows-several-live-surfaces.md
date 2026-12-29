### Changed

- **`flui-widgets`**: `Scene3dView::surface` adds a live child for each instance it is called with, so a
  cube has a widget on every face and a carousel one on every card. The scene's depth decides which is
  seen, where cards cross too, and a tap goes to the nearest one that is hit there. A child keeps its state when other surfaces come
  and go ([ADR-0438](/docs/adr/ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)).
- **`flui-objects`**: `RenderScene3dView::surfaces` and `set_surfaces` take a slice of `SurfaceBinding`
  in place of `binding` and `set_surface_binding`, and `pick` takes the bindings to map a hit by.

### Added

- **`flui-painting`**: `Scene3d::raycast_all` answers every instance under a point, the nearest first.

### Fixed

- **`flui-widgets`**: a surface whose size is zero or not finite no longer hides the whole scene.
