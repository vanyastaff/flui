### Added

- **`flui-painting`**: a `.glb` whose vertices are integers reads (`KHR_mesh_quantization`, which `gltfpack` and
  other tools write by default), and so do the texture coordinates `KHR_texture_transform` moves and the set
  `texCoord` names.

### Changed

- **`flui-painting`**: a `.glb` that requires an extension FLUI does not read, such as Draco compression, is refused
  with the new `GlbError::UnreadExtension`, which names it. It was read as if the extension were not there.

### Fixed

- **`flui-painting`**: a map a `.glb` reads at other texture coordinates than the first map of its material is left out.
  It was drawn over the wrong places. Without its map a glow is off and a metallic-roughness surface is no metal,
  where the whole surface glowed or was a mirror.
