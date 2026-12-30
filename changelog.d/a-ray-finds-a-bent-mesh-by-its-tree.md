### Changed

- **`flui-painting`**: `Scene3d::raycast` finds a mesh that its joints or its morph targets move by the tree of
  the mesh, and asks for the vertices the ray comes near alone. A tap on a character of 13 000 vertices took
  1.4 ms and takes 12 µs, and nothing is prepared for a pose (ADR-0592).
