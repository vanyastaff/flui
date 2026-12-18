### Added

- **`flui-engine`**: `FilterQuality::High` reads the 4x4 Mitchell-Netravali cubic (`B = C = 1/3`)
  of level zero where an image draw or an image shader magnifies along both axes, in the draw's
  own pass, with premultiplied and colour-filtered taps and a premultiplied clamp; `Medium` and
  `High` filter a decoded image's mip chain with up to 4x anisotropy (ADR-0457).
- **`flui-engine`**: a decoded image wider or taller than the GPU's texture side draws in tiles
  with a two-texel apron instead of being refused; the tiles are one texture-cache entry. An
  image shader, a textured mesh or a 3D material of such an image is refused with the `flui.gpu`
  events `image_shader_image_not_loaded` and `material_image_not_loaded`.
- **`flui-painting`**: `VertexMode` (`Triangles`, `TriangleStrip`, `TriangleFan`) and
  `VertexBlendMode`, the Porter-Duff and arithmetic modes that combine a mesh's vertex colours
  with its paint's shader.
- **`flui-engine`**: a vertex mesh painted with an image shader samples it at each vertex's
  texture coordinate (its position where the mesh has none) and combines the sample with the
  vertex colour by the vertex blend mode.

### Changed

- **`flui-painting`**: `Canvas::draw_vertices(mesh, blend_mode, paint)` takes a `VertexMesh`,
  which carries a `VertexMode` and `u32` indices, and a `VertexBlendMode`; `Modulate` keeps the
  previous drawing. `DrawOp::Vertices` gains `blend_mode`, and the fingerprint reads it and the
  mesh's mode.
- **`flui-engine`**: a vertex index past the mesh's vertex count fails the frame with
  `GeometryError::VertexIndexOutOfRange`, and a strip or a fan whose triangle list the recording
  budget cannot hold fails it with a limit, where such a mesh was dropped without a word.
