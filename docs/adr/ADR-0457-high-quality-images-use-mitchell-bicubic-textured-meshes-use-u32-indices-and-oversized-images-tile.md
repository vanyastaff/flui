# ADR-0457: High-quality images use Mitchell bicubic filtering, textured meshes use `u32` indices, and oversized images tile with an apron

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0422](ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md) (mip chains for
  `FilterQuality::Medium` and `High`),
  [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md) (closed
  pipeline key space)
- **Sources:** `crates/flui-painting/src/paint/canvas.rs` (`FilterQuality`),
  `crates/flui-painting/src/display_list/payload.rs` (`VertexMesh`),
  `crates/flui-engine/src/painter/draw.rs` (`draw_vertices`),
  `crates/flui-engine/src/resources/mipmap.rs`,
  Skia `SkCubicResampler::Mitchell()` (`B = 1/3, C = 1/3`),
  `wgpu-types` 31.0.1 (`SamplerDescriptor::anisotropy_clamp`).

## Context and problem statement

Four image-sampling and mesh limits remain in `flui-painting` and `flui-engine`:

| Fact | Evidence |
|---|---|
| `FilterQuality::Medium` doc claims bicubic interpolation while the engine draws trilinear mipmaps for both `Medium` and `High` | `crates/flui-painting/src/paint/canvas.rs:52-63` |
| The one image sampler sets `anisotropy_clamp: 1`, and the shader takes the larger axis as the footprint, so oblique or non-uniformly scaled images blur along the shorter axis | `crates/flui-engine/src/replay.rs:216-229`, `crates/flui-engine/src/shaders/texture_instanced.wgsl:162` |
| `VertexMesh::indices` is `Vec<u16>` (capped at 65 535 vertices) and `FramePainter::draw_vertices` copies `tex_coords` into the vertex buffer without binding any texture | `crates/flui-painting/src/display_list/payload.rs:175`, `crates/flui-engine/src/painter/draw.rs:639-656` |
| Any decoded image wider or taller than `device.limits().max_texture_dimension_2d` is refused at upload, the draw dropped with a log line, and the refusal is not cached, so it repeats every frame | `crates/flui-engine/src/resources/texture_cache.rs:298-303`, `crates/flui-engine/src/record/batches/images.rs:391-393` |
| An image texture holds straight alpha in `Rgba8Unorm`; at `Medium` and `High` a footprint above one texel is filtered by the sampler and premultiplied after, so a shrunk transparent image darkens at its edges | `crates/flui-engine/src/resources/texture_cache.rs:28`, `shaders/texture_instanced.wgsl:160-168`, `shaders/mipmap_downsample.wgsl:38-48` |
| `RenderImage` has no filter quality and paints at `Low`, so the image widget never reaches a mip chain | `crates/flui-objects/src/image/render_image.rs:425` |

How should `flui-engine` implement `FilterQuality::High` bicubic resampling and anisotropy, wire
textured `VertexMesh` draws with `u32` indices, and display images larger than the GPU texture
dimension limit without seams?

Targets, each held by a test in Confirmation:

| Target | Bar |
|---|---|
| `FilterQuality::High` magnification of a high-contrast step | Mitchell-Netravali (`B = 1/3, C = 1/3`) 4x4 tap filter matches analytical Mitchell weights within `1` code of `255`, with `0` extra render passes |
| `FilterQuality::Medium` and `High` anisotropy | `anisotropy_clamp = 4` (clamped to adapter support) on trilinear samplers |
| Textured `VertexMesh` with > 65 535 vertices | draws without index truncation and samples the paint's `Shader::Image` at interpolated `tex_coords`, modulated by vertex `colors` |
| Oversized image (> `max_texture_dimension_2d`) | tiles into textures with a 1-texel overlap border and reads back with `0` seam pixels |

## Decision drivers

- **Honest `FilterQuality` contract:** `None` = nearest, `Low` = bilinear (base level), `Medium` =
  trilinear mipmaps + anisotropy, `High` = trilinear mipmaps + anisotropy on minification and
  Mitchell-Netravali bicubic on magnification.
- **Zero extra passes for bicubic:** a 4x4 cubic filter evaluated via 4 bilinear taps (or 16
  texel fetches in the fragment shader) adds no intermediate texture or render pass.
- **No silent vertex truncation:** `u32` indices lift the 65 535-vertex cap directly in
  `VertexMesh` and `Canvas::draw_vertices` (pre-1.0).
- **A mesh in any of the modes other toolkits draw:** strips and fans (Flutter's `VertexMode`,
  Skia's `SkVertices::VertexMode`) and a mode that combines vertex colours with the shader, held by
  type so a mode the pipeline cannot evaluate does not compile.
- **Apron-padded tiling for oversized images:** clamping a tile at its edge produces visible
  bilinear or bicubic seams unless each interior tile carries a 1-texel (2-texel for bicubic) apron
  of neighboring source texels.

## Considered options

1. **Catmull-Rom (`B = 0, C = 1/2`) vs Mitchell-Netravali (`B = 1/3, C = 1/3`) for `High`:**
   Catmull-Rom is sharper but introduces stronger ringing halos on UI screenshots and text.
   Mitchell-Netravali (`B = 1/3, C = 1/3`, Skia's default `SkCubicResampler::Mitchell`) balances
   sharpness and ringing across photos and UI content.
2. **4-tap hardware bilinear trick vs 16-tap `textureLoad` for bicubic:**
   Because Mitchell-Netravali has negative outer lobes, the 4-tap bilinear trick requires positive
   weights per tap pair (which holds for B-spline, not Mitchell). For Mitchell, 16 `textureLoad`
   fetches from mip 0 (exact texel coordinates with clamped/tiled wrap) give exact weights and
   avoid half-texel bilinear precision drift on mobile GPUs.
3. **Keep `Vec<u16>` + chunk meshes internally vs switch `VertexMesh::indices` to `Vec<u32>`:**
   `wgpu::IndexFormat::Uint32` is universal on every backend including WebGL2 (`OES_element_index_uint`
   is core in WebGL2 / GLES 3.0). Switching `VertexMesh::indices` to `Vec<u32>` avoids complex
   vertex-reindexing splits and matches `Mesh3d`.
4. **Refuse oversized images vs tile with apron:**
   Tiling inside `ImageCache` with a 2-texel apron per interior edge (covering both bilinear and
   4x4 bicubic support) and splitting the draw quad into per-tile sub-quads lets any panoramas,
   maps, or long screenshots render without changing `Canvas::draw_image`.
5. **Strips and fans as a GPU topology vs expanded at recording:** a strip drawn with
   `PrimitiveTopology::TriangleStrip` needs a pipeline per topology and cannot share a draw call
   with a list; expanding it to a list at recording costs `3(n − 2)` indices instead of `n` and
   keeps one pipeline and the batching of neighbouring meshes. Expansion is chosen.
6. **Vertex blend mode as `BlendMode` refused at recording vs a `VertexBlendMode` enum:** the
   first admits every mode in the type and fails the frame for an advanced one; the second states
   in the type which modes the textured pipeline evaluates. The enum is chosen.
7. **Straight texels premultiplied per fragment vs premultiplied texels:** filtering straight
   texels in hardware and premultiplying after darkens a transparent edge, and the software bilinear
   that avoids it cannot serve trilinear, anisotropic or bicubic reads; premultiplying once at
   upload makes every hardware filter correct. Premultiplied texels are chosen.
8. **The image widget at `Low` vs `Medium` by default:** `Low` costs no mip chain and aliases a
   picture shrunk to a thumbnail; `Medium` costs a third more texture memory for images drawn
   below their size. `Medium` is chosen.

## Decision

### §1. `FilterQuality` contract, anisotropy, and Mitchell bicubic

- Update `FilterQuality::Medium` doc to state trilinear mipmapped sampling (with up to 4x
  anisotropic filtering where the sampler uses mipmaps).
- Update `FilterQuality::High` doc and shader path:
  - Minification (`scale < 1.0`): trilinear mipmapped sampling with `anisotropy_clamp = 4`.
  - Magnification (`scale > 1.0` on either axis): Mitchell-Netravali bicubic (`B = 1/3, C = 1/3`)
    evaluated over the 4x4 neighborhood of mip 0 in the image fragment shader, clamping final
    premultiplied alpha to `0.0..=1.0` and RGB to `0.0..=alpha` so negative cubic lobes never
    produce out-of-gamut premultiplied values.
- The bicubic branch is selected by a specialization/uniform flag on the existing image shader
  pipeline or one dedicated `TextureBicubic` pipeline in `PipelineSet::deferred`, keeping zero
  extra render passes.

### §2. Textured `VertexMesh` with `u32` indices

- Change `VertexMesh::indices` and `Canvas::draw_vertices` from `Vec<u16>` / `&[u16]` to
  `Vec<u32>` / `&[u32]`.
- When `paint.shader` is `Shader::Image(img_shader)` and `tex_coords` is `Some(_)`,
  `DrawBatcher::draw_vertices` routes to the textured mesh pipeline (using `wgpu::IndexFormat::Uint32`),
  binding the decoded image and sampler and multiplying the sampled texel by the interpolated
  vertex color (or white if `colors` is `None`).
- When `paint.shader` is not `Shader::Image`, `draw_vertices` continues to draw colored triangles
  with `wgpu::IndexFormat::Uint32`.

- `VertexMesh` gains `mode: VertexMode` (`Triangles`, `TriangleStrip`, `TriangleFan`), and
  `Canvas::draw_vertices` takes it. Recording expands a strip or a fan to a triangle list over the
  same `u32` indices (a strip of `n` indices gives `n − 2` triangles, alternate ones wound back),
  so the GPU draws one topology and a mesh of any mode batches with its neighbours.
- `Canvas::draw_vertices` takes `blend_mode: VertexBlendMode`, the mode that combines each
  vertex's colour (the destination) with the paint's shader sampled at its texture coordinate (the
  source), as Flutter's `Canvas.drawVertices(vertices, blendMode, paint)` does; the paint's own
  blend mode composites the result over the canvas. `VertexBlendMode` lists the separable
  Porter-Duff and arithmetic modes the textured pipeline evaluates per fragment (`Modulate` gives
  today's product), so an advanced mode does not compile. With no shader the vertex colour is
  drawn; with no colours, the shader.

### §3. Apron-padded tiling for oversized images

- When a decoded `Image`'s width or height exceeds `max_texture_dimension_2d` (or a test-injected
  tile limit), `ImageCache` uploads it as a grid of `tile_size = max_dim - 4` logical tiles,
  each padded with a 2-texel apron copied from adjacent source pixels (clamped at image borders).
- `FramePainter` emits one textured quad per visible tile whose UV rect maps strictly to the
  inner logical region of that tile, so bilinear and 4x4 bicubic taps near tile edges read real
  neighbor texels from the apron with zero visible seams.
- Total tile memory is charged against `ImageCache`'s existing byte budget.

### §4. Image textures hold premultiplied texels

A decoded image is premultiplied once, on the GPU, by the pass that uploads it, and its texture
and every mip level hold premultiplied texels. Every quality then filters premultiplied values in
hardware: `None` nearest, `Low` bilinear at level 0, `Medium` and `High` trilinear with
anisotropy, `High` magnification by §1's Mitchell filter. The software bilinear of modes 2 and 3
and the per-fragment premultiply (`image_source_filter.wgsl`) go, and one sampling path serves all
four qualities. A KTX2 image whose blocks upload as they are keeps its straight alpha and the
premultiply after the sample, since blocks cannot be premultiplied without decoding them; its
edge under minification darkens as today. Mips stay averaged in the gamma encoding the
compositor blends in; averaging in linear light belongs with a compositor that blends in linear
light (the colour direction of the engine-capabilities spec).

### §5. The image widget states its quality

`RenderImage` and `Image` (the widget) gain `filter_quality: FilterQuality`, defaulting to
`Medium`, so a picture drawn smaller than its pixels reads its mip chain and does not alias. An
application that wants the cost of `Low` states it.

### §6. An oversized image is refused once, by type

Until §3's tiling is built, an image above the device limit is refused at its first upload with
a new `Error::ImageExceedsDeviceLimit { width, height, limit }`, the refusal is kept in the cache
under the image's key, and the draw is counted under a new `RasterCounters::images_refused` with one
trace event per image, not one per frame.

## Consequences

- **Good:** `FilterQuality::Medium` and `High` match their documented behavior; magnified images
  gain crisp Mitchell-Netravali resampling with no extra render pass.
- **Good:** `draw_vertices` supports > 65 535 vertices and textured sprite/UI meshes.
- **Good:** a shrunk transparent image keeps its edge colour, and one sampling path serves every
  quality.
- **Bad:** an image drawn by the widget at its default costs a mip chain, a third more memory.
- **Good:** oversized images render without seams instead of failing silently or returning an
  upload error.
- **Bad:** `VertexMesh::indices` doubles index buffer memory for small meshes (2 bytes -> 4 bytes
  per index); acceptable because 2D vertex meshes are small and `Mesh3d` already uses `u32`.
- **Neutral:** `FilterQuality::High` adds 16 texel loads per magnified fragment only when `High`
  is requested and magnification occurs.

## Confirmation

- `flui-engine`:
  - `bicubic_high_quality_matches_mitchell_weights_and_clamps_premul` (golden + readback of a
    magnified step edge under `FilterQuality::High` vs analytical Mitchell weights, asserting
    `0 <= rgb <= alpha <= 255`).
  - `textured_vertex_mesh_above_65536_vertices_samples_image` (draws a textured mesh with > 65 536
    vertices and verifies sampled texels + vertex color modulation by readback).
  - `oversized_image_tiles_without_seams` (uses a lowered tile limit to tile a gradient/checker
    image across 2x2 tiles and verifies 0 seam error along both interior tile boundaries under
    `Low` and `High`).
  - `vertex_modes_draw_as_their_triangle_lists` (a strip and a fan over the same points read back
    as the triangle list they expand to, both windings included).
  - `vertex_blend_mode_combines_colours_with_the_shader` (`Modulate`, `Src`, `Dst` and `SrcOver`
    over a textured mesh with vertex colours read back as the mode's formula; an advanced mode
    is not a `VertexBlendMode`).
- `flui-engine`: `shrunk_transparent_image_keeps_its_edge_colour` (a white disc on transparency
  drawn at a quarter size under `Medium` and `High` reads back with no texel darker than the
  disc's colour times its alpha); `oversized_image_is_refused_once` (two frames drawing an image
  above a lowered limit count two `images_refused` and one trace event).
- `flui-objects`: `render_image_defaults_to_medium_quality`.
- `flui-painting`: `FilterQuality` doc comments match the engine's exact behavior.
