### Fixed

- **`flui-engine`**: a live 2D surface on a mesh of a `Scene3d` (`PbrMaterial::try_live_2d_surface`,
  `Scene3dView::surface`) no longer shimmers where it is shown smaller than its size.
- **`flui-engine`**: the textures of a mesh that turns from the camera stay sharp along the way it does not
  recede.
