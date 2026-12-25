### Added

- **`flui-painting`**, **`flui-engine`**: `Canvas::draw_vertices` reads any shader at the mesh's
  texture coordinates: a gradient and a fragment program too, where it read an image and drew the
  vertex colours for the rest. `VertexBlendMode` combines what is read with the vertex colours
  ([ADR-0457](/docs/adr/ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md)).
- **`flui-engine`**: `ProgramDraws::vertex_mesh` has a fragment program's pipelines for a vertex mesh
  built ahead of the frames.

### Fixed

- **`flui-engine`**: a fragment program as an image filter over a backdrop filter draws over the
  panel alone, not over a ring as wide as the backdrop blur's reach around it.
- **`flui-engine`**: a layer blur with `TileMode::Clamp`, as the first step of its filter, fills what
  its clips show wherever its content lies within 2^24 pixels; it vanished once
  the content was about a viewport away.
