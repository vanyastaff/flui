### Fixed

- **`flui-painting`**: a tap on a 3D scene goes through the holes of a cut-out material to what shows in
  them, in the scene or behind its view. `Scene3d::raycast` and `raycast_all` met the whole mesh.
