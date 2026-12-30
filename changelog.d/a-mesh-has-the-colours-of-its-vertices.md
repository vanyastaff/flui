### Added

- **`flui-painting`**: `Mesh3d::with_colors` gives each vertex a `VertexColor3d`, a factor of the base colour and
  its alpha, and `Mesh3d::colors` answers them. A `.glb` brings its `COLOR_0`, also packed with the `COLOR` filter of
  meshopt, and `Scene3d::encode_single_mesh_glb` writes it: a model coloured by its vertices was drawn white.

### Changed

- **`flui-engine`**: the tangent of a 3D vertex is of 16-bit shares on the device, which leaves the colour its room
  in the 48 bytes a vertex had.
