### Added

- **`flui-engine`**: an image wider or taller than the device's largest texture draws under an image
  shader, over a vertex mesh, in a fragment program and as a 3D material's map, and so do an HDR
  image, one with a gain map and a `KTX2` image with a level that fits. Each was refused
  ([ADR-0457](/docs/adr/ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md)).
- **`flui-foundation`**: `half_float::encode` and `half_float::decode`.

### Changed

- **`flui-engine`**: such an image shown smaller than it is reads the levels of its mip chain that
  fit one texture, in place of tiles of its full size: it no longer aliases, and holds a third of
  the memory or less.

### Fixed

- **`flui-engine`**: a fragment program registered again without `ProgramDraws::vertex_mesh` lets go
  of the shader module its meshes were drawn with.
