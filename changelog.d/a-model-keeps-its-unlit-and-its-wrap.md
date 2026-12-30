### Added

- **`flui-painting`**: `PbrMaterial::unlit` leaves a 3D surface out of the light and of the tone map: it shows its base
  colour as the same colour is drawn in the plane, for a screen, a label or a model whose light is painted. A `.glb`
  brings it with `KHR_materials_unlit`, a file that requires the extension is read, and
  `Scene3d::encode_single_mesh_glb` writes it.
