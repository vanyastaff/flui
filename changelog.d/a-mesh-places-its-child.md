### Added

- **`flui-painting`**: `Scene3d::surface_transform` and `surface_transform_at` map a surface on a mesh to the
  view, `Scene3d::may_show` answers whether an instance may be seen, and `PbrMaterial::is_translucent` whether
  it is blended.

### Fixed

- **`flui-widgets`**: a widget on a mesh of a `Scene3dView` stands where the mesh shows it for screen readers,
  tests and an input method's caret, and one on a face turned away is not read out. A drag over a turned face
  follows the pointer.
- **`flui-painting`**: `Scene3d::raycast` meets the back of a translucent mesh, which is drawn.
