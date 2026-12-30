### Added

- **`flui-painting`**: a `.glb` whose vertices are integers reads (`KHR_mesh_quantization`, which `gltfpack` and
  other tools write by default), and so do the texture coordinates `KHR_texture_transform` moves and the set
  `texCoord` names.

### Changed

- **`flui-painting`**: a `.glb` that requires an extension FLUI does not read, such as Draco compression, is refused
  with the new `GlbError::UnreadExtension`, which names it. It was read as if the extension were not there.
- **`flui-painting`**: texture coordinates in integers are shares of the largest only where their accessor is
  `normalized`, as glTF says. They were in every file.

### Fixed

- **`flui-painting`**: a map a `.glb` reads at other texture coordinates than the first map of its material is left out.
  It was drawn over the wrong places. Where it held the glow or the metal of a surface, the surface has none.
- **`flui-painting`**: the tangents of a mesh on a small part of a texture are computed from it. Under a hundred
  millionth of its area a triangle was passed over.
