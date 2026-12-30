### Added

- **`flui-painting`**: a vertex of a 3D mesh follows any number of joints, and a `.glb` brings every row of them it
  has (`JOINTS_1` and on). `Mesh3d::with_joints` takes a `MeshJoints`, collected from a `VertexJoints` of four or
  from a longer list for each vertex
  ([ADR-0592](/docs/adr/ADR-0592-a-mesh-that-bends-at-its-joints-is-bent-once-before-the-passes-that-draw-it.md)).
