### Added

- **`flui-painting`**: `MeshInstance3d::is_mirrored` says whether the transform and the pose of an instance
  mirror its mesh.

### Fixed

- **`flui-engine`**, **`flui-painting`**: a 3D mesh whose transform or pose mirrors it, such as the second of two
  symmetric parts of a `.glb`, shows its outside. It was drawn inside out, and a tap met the inner side
  ([#5127](https://github.com/vanyastaff/flui/issues/5127)).
