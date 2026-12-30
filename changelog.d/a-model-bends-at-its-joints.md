### Added

- **`flui-painting`**: a 3D mesh bends at its joints. `Mesh3d::with_joints` states which joints each vertex
  follows and `MeshInstance3d::posed` where a `SkinPose3d` puts them; a tap, a child on the mesh and
  its shadow go with the pose. `Scene3d::from_glb_bytes` and `Model3d::from_glb_bytes` read the skins of a
  `.glb`, so a character plays its animations (ADR-0592).
- **`flui-engine`**: a bent mesh is drawn by every pass from vertices bent once in the frame, on every
  target.

### Changed

- **`flui-painting`**: a `.glb` mesh whose node has a skin stands where its joints are, as glTF states. It
  stood where its node is, in the shape it was modelled in.
