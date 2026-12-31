### Added

- **`flui-painting`**: a 3D mesh changes its shape. `Mesh3d::with_morph_targets` states other shapes of it as
  the vertices they move, `MeshInstance3d::morphed` and `Scene3d::with_morph_weights` how much of each is
  shown; a tap, a child on the mesh and its shadow go with the shape. `Scene3d::from_glb_bytes` and
  `Model3d::from_glb_bytes` read the morph targets of a `.glb` with their names and weights, so a face
  plays its expressions ([ADR-0600](/docs/adr/ADR-0600-a-mesh-has-other-shapes-as-the-vertices-they-move-and-an-instance-says-how-much-of-each.md)).
- **`flui-painting`**: `MeshInstance3d::is_bent` says whether an instance is drawn elsewhere than its mesh was
  made.

### Fixed

- **`flui-painting`**: the sparse accessors of a `.glb` are read. They were passed over, and the mesh was drawn
  with the values under them. Indices of a mesh that name no view of their own stay refused.
- **`flui-painting`**: a 3D model whose pose alone changes is drawn anew. A repaint compared the instances of a
  scene without their poses and kept the picture before, so an animated model could stand still on screen.
