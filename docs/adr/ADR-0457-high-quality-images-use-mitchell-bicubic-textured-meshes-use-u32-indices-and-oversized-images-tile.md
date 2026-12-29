# ADR-0457: High-quality images use Mitchell bicubic filtering, textured meshes use `u32` indices, and oversized images tile with an apron

- **Status:** Accepted (2026-12-18)
- **Date:** 2026-12-16
- **Revised:** 2026-12-29, one clamp for every cubic keeps an extended colour (§1), and only a slot at `None` is read as given (§3);
  2026-12-25, an image past the texture side is held as the levels of its chain that
  fit, for every reader, and tiles only where an image draw shows more than they hold (§3); a
  gradient, a colour and a fragment program are read at a mesh's texture
  coordinates as an image is, and a vertex blend mode is a formula with factors (§2)
- **Superseded-by:** [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  for the taps an image draw and an image shader load one by one (option 2, §1), the colour filter on
  each (option 2, §1) and the anisotropic image sampler with its target (option 5, §1);
  [ADR-0564](ADR-0564-a-fragment-programs-image-is-tiled-by-the-sampler-and-read-at-the-footprint-it-names.md)
  §3 only for a fragment program reading its image as given
- **Related:** [ADR-0422](ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md) (mip chains for
  `FilterQuality::Medium` and `High`),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md) (closed
  pipeline key space)
- **Sources:** `crates/flui-painting/src/paint/canvas.rs` (`FilterQuality`, `VertexMode`,
  `VertexBlendMode`), `crates/flui-painting/src/display_list/payload.rs` (`VertexMesh`),
  `crates/flui-engine/src/shaders/cubic.wgsl`, `crates/flui-engine/src/shaders/texture_instanced.wgsl`,
  `crates/flui-engine/src/shaders/image_shader.wgsl`, `crates/flui-engine/src/pipelines/samplers.rs`,
  `crates/flui-engine/src/record/batches/vertices.rs` (`draw_vertices`),
  `crates/flui-engine/src/record/batches/images.rs` (`LoadedImage::append`),
  `crates/flui-engine/src/resources/texture_cache.rs` (`TileGrid`), Skia
  `SkCubicResampler::Mitchell()` (`B = 1/3, C = 1/3`), Flutter `Canvas.drawVertices`,
  `wgpu-core` 31.0.1 `Device::create_sampler` (anisotropy clamp).

## Context and problem statement

Four image-sampling and mesh limits stood in `flui-painting` and `flui-engine`:

| Fact | Where it stood |
|---|---|
| `FilterQuality::Medium`'s doc claimed bicubic interpolation while the engine drew trilinear mipmaps for both `Medium` and `High` | `FilterQuality` |
| The one linear sampler every image draw bound set `anisotropy_clamp: 1`, so an oblique or non-uniformly scaled image blurred along its shorter axis | `GpuReplay::default_sampler` |
| `VertexMesh::indices` was `Vec<u16>` (at most 65 536 vertices) and `draw_vertices` copied `tex_coords` into a vertex buffer no texture was bound to | `VertexMesh`, `DrawBatcher::draw_vertices` |
| A decoded image wider or taller than `max_texture_dimension_2d` was refused at upload and its draw dropped | `TextureCache::validate_extent`, `load_image` |

How should `flui-engine` resample `FilterQuality::High`, filter anisotropically, draw a textured
`VertexMesh` with `u32` indices, and show an image larger than the GPU's texture side without
seams?

Targets, each held by a test in Confirmation:

| Target | Bar |
|---|---|
| `FilterQuality::High` magnification of a high-contrast step | each pixel within `1` code of the Mitchell-Netravali (`B = C = 1/3`) 4x4 filter computed in `f64`, `0 <= rgb <= alpha`, `0` extra render passes and draws against `Low` |
| `FilterQuality::Medium` and `High` anisotropy | `anisotropy_clamp = 4` on the decoded image's trilinear sampler, `1` on every other sampler |
| `VertexMesh` in a shader, of more than 65 536 vertices too | reads an image, a gradient or a program at the interpolated texture coordinates, within `1` code of a rectangle of the same paint, combined with the vertex colours |
| Image past the texture side, shown close | tiles with a 2-texel apron and reads back with `0` pixels more than `2` codes from the image drawn whole, at `Low` and `High` (the rasterizer snaps a part's corners apart from the whole quad's) |
| Image past the texture side, shown smaller | `0` pixels more than `3` codes from the image drawn whole, at `Medium` and `High`; holds at most `4/3` of a texture of the texture side for the readers of premultiplied texels, and as much again for those of texels as given |
| Image past the texture side sampled by a shader, a mesh, a program or a 3D card, or drawn with a range or from `KTX2` | `0` pixels more than `6` codes from the image drawn whole, for a picture whose levels are close |

## Decision drivers

- **Honest `FilterQuality` contract:** `None` = nearest, `Low` = bilinear of level zero, `Medium` =
  trilinear mipmaps with anisotropy, `High` = `Medium` where the draw minifies and the Mitchell
  cubic where it magnifies.
- **No extra pass for the cubic:** the filter runs in the image draw's own fragment.
- **No silent vertex truncation:** `u32` indices lift the 65 536-vertex cap in `VertexMesh` and
  `Canvas::draw_vertices` (pre-1.0).
- **A mesh in any of the modes other toolkits draw:** strips and fans (Flutter's `VertexMode`,
  Skia's `SkVertices::VertexMode`) and a mode that combines vertex colours with the shader, held by
  type so a mode the pipeline cannot evaluate does not compile.
- **No refusal without a word:** an image the engine cannot draw is refused with a typed error or
  an event at each draw.

## Considered options

1. **Catmull-Rom (`B = 0, C = 1/2`) vs Mitchell-Netravali (`B = C = 1/3`) for `High`:** Catmull-Rom
   is sharper and rings more on UI screenshots and text. Mitchell-Netravali, Skia's
   `SkCubicResampler::Mitchell`, balances sharpness and ringing. Chosen.
2. **Nine bilinear taps vs sixteen `textureLoad` taps:** the bilinear trick needs positive weights
   per tap pair (a B-spline), which Mitchell's negative outer lobes break, and it interpolates
   straight texels in the sampler, which darkens an opaque texel beside a transparent one. Sixteen
   loads of level zero, each premultiplied and passed through the image's colour filter before it
   is weighed, give the exact weights. Chosen.
3. **Reuse the effect resampler vs the image draw's own fragment:** the engine's resample pass
   (`effects/resample.wgsl`) already weighs Mitchell taps, but it reads a whole offscreen texture
   in a pass of its own. The image draw keeps its pass; the weights are one WESL module
   (`cubic.wgsl`, `mitchell_weights` and `clamp_to_span`) both import. Chosen.
4. **When the cubic reads:** a footprint stretched along one axis and compressed along the other
   (an oblique image) has texels to average along one axis; the cubic reads level zero only and
   would alias there. The cubic reads where the largest singular value of the pixel-to-texel map
   is below `0.999`, so the draw magnifies along both axes, as Skia's legacy `kHigh` chose the
   cubic only when the smaller scale was at least one; any other footprint takes the `Medium`
   path. At one texel per pixel the bilinear read stays: the cubic weighs a texel centre's
   neighbours by `1/18` and would soften an unscaled image.
5. **One sampler for every read vs one per use:** the replay's linear sampler is also bound by
   composited layers, offscreen reads and 3D cards, which read at one texel per pixel and gain
   nothing from anisotropy, and `ExternalSampling::Linear` promises none. A separate trilinear
   image sampler carries the anisotropy. Chosen.
6. **Keep `Vec<u16>` and split meshes vs `Vec<u32>`:** `wgpu::IndexFormat::Uint32` is core on every
   backend wgpu targets, WebGL2 included. Chosen.
7. **Strips and fans as a GPU topology vs expanded at recording:** a strip drawn with
   `PrimitiveTopology::TriangleStrip` needs a pipeline per topology and cannot share a draw with a
   list; expanding it costs `3(n − 2)` indices instead of `n` and keeps one pipeline. Expansion is
   chosen.
8. **Vertex blend mode as `BlendMode` refused at recording vs a `VertexBlendMode` enum:** the enum
   states in the type which modes the textured pipeline evaluates. Chosen.
9. **Refuse oversized images vs tile with an apron:** tiles let panoramas, maps and long
   screenshots draw without changing `Canvas::draw_image`. Chosen for image draws.
10. **What a reader of one texture draws from where the image does not fit it:**
    - *Refuse the image:* the panorama that a card, a mesh or a shader shows is not there. Rejected.
    - *Tile it for every reader:* an image shader, a mesh or a 3D material samples at any point it
      is handed, so each fragment would choose a tile. Rejected.
    - *A mip chain a tile:* an image draw alone gains from it, each level needs an apron of its own,
      and a panorama of 20 000 by 10 000 texels shown in a card takes 1.07 GB. Rejected.
    - *The levels of its chain that fit:* one texture, which every reader samples as it samples any
      image, a quarter of that memory or less, and the texels a small view asks for. A close
      view asks for more than they hold, which the tiles of option 9 give an image draw. Chosen.

## Decision

### §1. `FilterQuality` contract, anisotropy, and Mitchell bicubic

- `FilterQuality::Medium` is trilinear through the image's mip chain with up to 4x anisotropy where
  a texel covers less than a pixel, and level zero's premultiplied bilinear taps where one covers a
  pixel or more. `High` is `Medium` where the draw minifies along either axis, and the 4x4
  Mitchell-Netravali filter (`B = C = 1/3`) of level zero where it magnifies along both.
- The cubic is a bit of the instance's source mode (`SOURCE_BICUBIC` in `texture_instanced.wgsl`,
  `TextureInstance::with_bicubic_magnification`) and a flag of the image shader's uniforms
  (`TILED_BICUBIC` in `include/tiled_read.wgsl`, packed by `TiledRead`): no pipeline and no pass
  is added. Both shaders gate it by `magnifies_for_cubic` of `cubic.wgsl`, the larger singular
  value of the pixel-to-texel map below `0.999`, so a draw at one texel per pixel keeps the
  bilinear read. Its sixteen taps go
  through `load_filtered_premultiplied_texel`, which clamps each to the draw's source sub-rectangle
  (mapped into its atlas page or tile) and runs the image's colour filter on it; the sum is clamped
  alpha first, then rgb to the colours it weighed, `0..=1` among them (`clamp_to_span`), so an
  overshoot stops at the brightest texel and an extended colour stays as it is. The image shader's
  taps follow its tile modes, a decal tap outside the image reads transparent.
- The derivatives of both shaders are taken before the first branch on a per-instance or
  per-fragment value (the `// wgsl-uniformity` comments of `texture_image.wgsl` and `image_shader.wgsl`).
- A decoded image's draw and the image shader bind `samplers::TRILINEAR_IMAGE`, whose
  `anisotropy_clamp` is `4` over three linear filters; wgpu lowers it to `1` on an adapter without
  `DownlevelFlags::ANISOTROPIC_FILTERING`. Straight-alpha mip-chain minification in
  `texture_instanced.wgsl` (`filter_trilinear_coverage`, `mode == 3u`) and `image_shader.wgsl`
  (`trilinearImage`) premultiplies each `textureLoad` tap before bilinear, trilinear and up to 4x
  major-axis anisotropic averaging so transparent straight-alpha texels do not darken opaque edges;
  gradients are computed on untiled coordinates before wrapping. Every other sampler keeps `1`.

### §2. `VertexMesh` with `u32` indices, its modes, and textured meshes

- `VertexMesh` is `{ mode: VertexMode, vertices, colors, tex_coords, indices: Vec<u32> }` and
  `Canvas::draw_vertices(mesh, blend_mode: VertexBlendMode, paint)` records it; the display list
  keeps the mode, and its fingerprint reads the mode and the blend mode.
- Recording expands a strip or a fan to a triangle list (a strip's odd triangles wound back, a fan
  about its first index); a list drops a trailing partial triangle. The list's length is checked
  against the recording budget before it is built, and a list past it, or past `u32::MAX`, fails
  the frame with a `Limit`. An index not below the vertex count is a
  `GeometryError::VertexIndexOutOfRange` fault of the mesh's display list, which leaves that
  list out of the frame (ADR-0463 §2).
- A paint with a shader draws the mesh as a shader fill (`ShaderFillGeometry::TexturedMesh`,
  vertex entry `vs_textured_mesh`), whichever the shader is: an image, a gradient, a colour or a
  fragment program. Each vertex carries its position, its texture coordinate (its position where
  the mesh has none, as in Flutter) and its colour, premultiplied, and the shader is read at the
  interpolated coordinate per fragment. A gradient takes the coordinate as a point of the mesh's
  local space and an image as a point from the corner of the mesh's bounds, each as it reads a point
  of any shape. A program has the pixel's own `at`, as over any shape, and takes the coordinate as
  `uv`, which is `0` to `1` over the mesh's bounds and goes past them where a coordinate does.
- The gradient is evaluated per fragment, not at the vertices: a mesh of two triangles shows every
  stop, and the picture does not depend on how finely the mesh is cut.
- `VertexBlendMode` combines the vertex colour (the destination) with what is read (the source)
  per fragment; the paint's blend mode then lays the result on the canvas. With no colours the
  shader is drawn alone. `VertexBlendMode` lists the Porter-Duff and arithmetic modes, `Modulate` by
  default, and each is one formula with factors in the uniforms (`VertexBlendFactors`,
  `include/vertex_blend.wgsl`), so no fragment chooses among fourteen branches.
- A program has a module for a shape, one for the tiles of a path (ADR-0555 §2) and one for a vertex mesh,
  since only the last reads a `uv` and a colour from its vertices. `ProgramDraws::vertex_mesh` has the warm-up
  build the last
  (ADR-0456 §1); a program that names no such use builds it at the first mesh it draws.
- A paint without a shader, and one whose image is not there yet, draws the vertex colours, or the
  paint's colour where the mesh has none, over `u32` indices.

### §3. An image past the texture side is the levels that fit, and tiles where it is shown close

- An image wider or taller than the cache's texture side (`max_texture_dimension_2d`, or a lower
  side a test sets) is held from the first level of its mip chain that fits it
  (`first_level`, `resources/texture_cache/reduced.rs`). Every reader samples that texture as it
  samples an image that fits: an image draw, an image shader, a textured mesh, a fragment program,
  a 3D material. Coordinates in texels are scaled to the texels held (`LoadedImage::sides`,
  `ShaderImage::sides`); `LogicalImage` sizes stay the image's.
- A decoded image is averaged down on the processor (`Reduction`): a texel is the mean of the
  texels it covers, weighed by the part covered and by alpha, as `mipmap_downsample.wgsl` makes
  a level of the one before. It goes out by bands and takes no second image in memory. The levels
  after it are made on the GPU. One entry serves every reader of premultiplied texels at every
  `FilterQuality`; a program's slot at `FilterQuality::None` and a material's data maps read them as given,
  and an image of a byte a channel
  has a second entry for those (ADR-0501 §1).
- A gain map past the side is averaged the same way, each channel by itself, and admitted at what
  it is held in (`HeldMap`, ADR-0477).
- A `KTX2` image uploads its own levels from the first that fits. One with none is refused
  (`TextureLoadError::Oversized`): an image draw writes `image_load_failed`, a shader and a
  material the `flui.gpu` events `image_shader_image_not_loaded` and `material_image_not_loaded`,
  last in `finish_frame`, once the frame's state is committed. A subscriber is user code, and a
  panic of it mid-recording would drop the encoder that holds the frame's mip chains.
- An image draw (`draw_image`, a region, a repeat, a nine-slice, an atlas) of a decoded SDR image
  takes tiles where a pixel steps over fewer than `2^level / √2` of its texels (`draws_tiles`):
  halfway, by ratio, between the first level held and the one before it. A tile is `side - 4`
  texels with a two-texel apron (`TILE_APRON`, `resources/texture_cache/tiles.rs`): an inner edge's
  apron holds the neighbouring tile's texels, an image edge's repeats the edge texel. The tiles
  carry one level. Where the frame has memory for the levels that fit and none for the tiles, the
  draw reads the levels (`load_image`), blurred, and no recording of it is kept, so that the next
  draw asks for the tiles again.
- The tiles are one cache entry, charged as the sum of their bytes and evicted together; a draw's
  `TextureKey` names its tile, so each tile binds and batches as a texture of its own on every
  replay path, the isolated coverage of a blend that must not fold included. The draw cuts each
  quad at the fractions of its source a tile holds and maps each part's UV into its tile's inner
  region, so the bilinear and cubic taps near a seam read the apron.
- An image with a range other than SDR (ADR-0477) has no tiles: its gain map and parameters are
  sampled at the whole image's coordinates, which a tile's UV does not give.

## Consequences

- **Good:** `FilterQuality::Medium` and `High` match their documents; a magnified image gains the
  Mitchell cubic in the pass it already had.
- **Good:** `draw_vertices` draws more than 65 536 vertices, strips and fans, and reads any shader at
  its texture coordinates.
- **Good:** an image past the texture side draws under every reader, shown small in one texture and
  one draw, shown close by an image draw without seams.
- **Bad:** `VertexMesh::indices` doubles index memory for small meshes; 2D meshes are small and
  `Mesh3d` already uses `u32`.
- **Bad:** an image shown both small and close holds the reduced levels and the tiles, and a reader
  that has no tiles shows the first level held magnified
  ([gaps](../gaps.md#image-sampling-limits-adr-0457-leaves)).
- **Neutral:** `High` adds sixteen texel loads per fragment only where the draw magnifies.

## Confirmation

- `flui-engine`:
  - `bicubic_high_quality_matches_mitchell_weights_and_clamps_premul`,
    `bicubic_high_quality_filters_the_sample_and_clamps_to_image_bounds`,
    `bicubic_weights_premultiplied_taps_at_a_transparent_edge`,
    `image_shader_high_quality_matches_mitchell_weights`,
    `an_image_shader_reads_its_tiled_plane`,
    `high_quality_at_one_texel_per_pixel_reads_the_texels`,
    `high_quality_minified_along_one_axis_reads_as_medium` and
    `high_quality_reads_the_cubic_over_a_ktx2_image` (`painter/tests/image_sampling.rs`):
    readbacks under a rotation and a scale that differs per axis against the Mitchell kernel
    computed in `f64`.
  - `the_bits_of_an_image_read_are_the_shaders` (`pipelines/fragment_program.rs`).
  - `textured_vertex_mesh_above_65536_vertices_samples_image`,
    `vertex_modes_draw_as_their_triangle_lists`,
    `vertex_blend_mode_combines_colours_with_the_shader` (every `VertexBlendMode`),
    `a_mesh_without_colours_draws_the_sample`,
    `a_mesh_without_texture_coordinates_samples_at_its_positions`,
    `a_textured_mesh_under_a_transform_samples_its_own_coordinates`,
    `a_texture_coordinate_past_f32_drops_the_mesh`,
    `a_mesh_of_an_image_without_a_level_that_fits_is_reported`,
    `a_panicking_subscriber_at_the_refusal_leaves_the_next_frame_working` and
    `a_material_image_without_a_level_that_fits_is_reported` (`painter/tests/textured_vertices.rs`).
  - `a_mesh_without_coordinates_shows_what_a_rectangle_shows`,
    `a_mesh_reads_its_paint_at_the_texture_coordinates`,
    `a_paint_combines_with_the_vertex_colours_by_the_mode`,
    `a_mesh_in_a_gradient_blends_as_a_rectangle_does` and
    `a_mesh_goes_on_in_the_next_segment_where_its_stops_find_no_room`
    (`painter/tests/vertex_shaders.rs`);
    `a_program_registered_for_a_vertex_mesh_builds_nothing_in_its_frame`
    (`gpu_context/warm_up_tests.rs`).
  - `a_vertex_index_past_the_vertex_count_is_refused_at_recording`,
    `a_strip_expansion_past_the_index_limit_is_refused_before_it_is_built` and
    `vertex_modes_expand_to_their_triangle_lists` (`record/batches/vertices.rs`).
  - `oversized_image_tiles_without_seams`,
    `a_region_of_a_tiled_image_reads_as_the_region_of_the_whole`,
    `every_image_route_draws_a_tiled_image_as_the_whole`,
    `a_tiled_image_under_an_isolated_coverage_blend_draws_each_tile`,
    `oversized_image_tiles_are_charged_and_evicted_as_one_entry` (`painter/tests/image_tiles.rs`).
  - `a_minified_image_past_the_texture_side_reads_the_levels_that_fit`,
    `every_reader_of_one_texture_draws_an_image_past_the_side`,
    `a_card_shows_an_image_past_the_texture_side`,
    `an_image_that_has_no_tiles_draws_the_levels_that_fit`,
    `a_draw_takes_tiles_for_the_finest_part_it_shows`,
    `a_close_draw_falls_back_to_the_levels_where_the_tiles_have_no_memory`,
    `an_image_with_a_gain_map_past_the_side_is_admitted_by_what_it_holds`,
    `an_hdr_image_past_the_side_keeps_its_range`,
    `an_image_past_the_texture_side_is_held_as_one_reduced_chain` and
    `a_ktx2_image_without_a_level_that_fits_is_refused` (`painter/tests/oversized_levels.rs`);
    `a_texel_is_the_mean_of_what_it_covers` (`resources/texture_cache/reduced.rs`).
- `flui-painting`: `two_vertex_draws_that_differ_in_the_blend_mode_have_distinct_fingerprints`;
  `FilterQuality`'s documents state the engine's behaviour.
