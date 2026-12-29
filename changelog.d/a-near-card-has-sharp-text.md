### Added

- **`flui-painting`**: `Scene3d::surface_zoom` answers how large an offscreen of a surface on a mesh has to be for
  a texel at each pixel that shows it, and `ShownPart` what a view shows of a flat surface.
- **`flui-layer`**: `MeshSurfaceLayer::with_zoom` and `zoom`.

### Changed

- **`flui-rendering`**: `PaintContext::with_mesh_surface` takes the zoom of the surface's offscreen; `[1.0; 2]` is
  its laid out size.

### Fixed

- **`flui-widgets`**: a widget on a mesh of a `Scene3dView` is sharp where the camera shows it larger than it is
  laid out: its text and edges have a texel for each pixel, up to four times the view.
- **`flui-engine`**: text of a `Card3d` turned in its plane at the scale of its scene is drawn from distance fields, as
  that of any other turned card is, and no longer from masks made for whole pixels.
