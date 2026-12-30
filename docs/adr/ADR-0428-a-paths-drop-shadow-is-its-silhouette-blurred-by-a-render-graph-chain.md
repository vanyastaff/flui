# ADR-0428: A path's drop shadow is its silhouette blurred by a render-graph chain

- **Status:** Accepted (2026-12-09)
- **Date:** 2026-12-09
- **Revised:** 2026-12-24: the pipelines are an entry of the warm-up's list, where a worker built them (ADR-0513 §4).
- **Revised:** 2026-12-25: §1's op carries no mapping to the root, which was the identity in every one (ADR-0102 §3).
- **Revised:** 2026-12-28: §1's op holds the tiles the path cache keeps for the path, and triangles for
  what those refuse, so the mask of §2 is anti-aliased and §3 has a pipeline for each.
- **Revised:** 2026-12-29: §2, the shadows one segment shows share their passes, and it draws their composites
- **Superseded-by:** [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md) for §2 the graph the passes join (the frame graph) and the tile (a transient of that graph)
- **Superseded-by:** [ADR-0545](ADR-0545-a-draws-blur-is-measured-in-its-own-space-and-the-map-carries-it-whole.md)
  for §1's deviation of each axis and §2's two axis passes, where a blur leans across the device's axes:
  the op holds what the map makes of its deviation, an elevation's shadow lands where the map takes half
  an elevation, and the second pass runs along a line
- **Related:** [ADR-0414](ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md) (the
  `RenderGraph` that schedules, aliases and discards the chain's passes),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md) (the
  chain's three pipelines join the warm-up's list, none is built on a warm frame)
- **Sources:** `google/skia` main, read 2026-12-10: `src/utils/SkShadowUtils.cpp`
  (`kConcaveBlurOnly_ShadowFlag`, the blur fallback) and `src/utils/SkShadowTessellator.cpp`;
  `flutter/flutter@b568f332e548921f4e5eefffa3c5996711e2ed60` ("New optimized general convex path
  shadow algorithm", #178370: Impeller's `shadow_path_geometry.cc` and its unit tests);
  `linebender/vello`, `vello_common`'s `blurred_rounded_rect.rs`

## Context and problem statement

`Canvas::draw_shadow(path, color, elevation)` reaches `flui-engine` as `DrawOp::Shadow`. A
rectangle, oval, rounded rectangle or rounded superellipse is one analytic instance of
`shadow.wgsl`: a Gaussian of `sigma = elevation` (device-scaled), moved half an elevation down, in
32% of the colour's alpha. Every other path, a star, a notched card, a speech bubble, a glyph
outline, was drawn as up to eight unblurred copies of its fill, each moved further down and right
with less alpha. That shadow has hard edges, no penumbra above or left of the shape, a different
alpha and a different reach from the analytic one, so one shape drawn two ways casts two shadows.

Scope: `flui-engine` (`record/batches/paths.rs`, `record/command_ir.rs`, `replay/path_shadow.rs`,
`shaders/effects/path_shadow.wgsl`, `pipelines/set.rs`, `pipelines/deferred.rs`). How does a path no analytic instance fits
cast the shadow the analytic instance casts?

## Decision drivers

- The same shadow as the analytic instance: one sigma, offset and alpha, isotropic, within 3
  levels of 255 of the separable Gaussian of the silhouette.
- Any path: concave, self-intersecting, with holes, under any 2D affine transform.
- The frame path builds no pipeline (ADR-0456) and a warm frame allocates nothing on the CPU
  (`warm_frame_allocations`).
- GPU memory and bandwidth bounded by what shows, not by the path or the blur: a clipped or
  off-screen shadow costs what its visible part costs, and a wide blur stays a bounded number of
  taps per pixel.
- One owner for transient textures: the render graph's pool, aliasing and `StoreOp::Discard`.

## Considered options

1. Keep the shifted copies.
2. A tessellated umbra and penumbra mesh, as Skia's `SkShadowTessellator` and Impeller's convex
   path shadow (#178370) build, with the blur only where the mesh does not apply.
3. The whole shadow through the existing image filter: fill the path into a full-viewport
   `Rgba8` layer and run `DrawItem::Filter` with a blur pass.
4. A coverage chain on the render graph: the silhouette into an `R8Unorm` mask tile, two passes of
   a separable Gaussian, a tinted composite at the offset.

## Decision

Chosen option: 4, because it is the only one that draws every path with the analytic instance's
Gaussian while its cost follows what shows: option 2 covers convex paths only, which both of its
sources fall back to a blur for, and option 3 spends four bytes per pixel of the whole viewport on
one channel of coverage.

### §1 Recording

```rust
// crates/flui-engine/src/record/command_ir.rs
pub(crate) struct PathShadowOp {
    pub(crate) silhouette: Silhouette,
    pub(crate) device_bounds: Rect<f64>,
    pub(crate) sigma: [f32; 2],               // along device x and y: a shadow's elevation × the
                                              // largest basis scale on both; a mask blur's sigma ×
                                              // each row norm of the linear part (ADR-0455 §2)
    pub(crate) offset: [f32; 2],              // (0, sigma / 2)
    pub(crate) color: [f32; 4],               // the colour at 32% of its alpha
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: Option<GroupClip>,
    pub(crate) record_error: Option<RecordError>,
}
pub(crate) enum Silhouette {
    Tiles { slot: EntryId, generation: Generation, place: TilePlacement },
    Triangles { vertices: BudgetVec<Vertex>, indices: BudgetVec<u32> },   // device pixels
}
pub(crate) enum DrawItem { /* … */ PathShadow(PathShadowOp), /* … */ }
```

`DrawBatcher::draw_shadow` tries the analytic instance first. Any other path, and a path or a stroke
with a mask filter no instance fits, goes through `DrawBatcher::cast_silhouette`: the op names the tiles
the path cache keeps for it ([ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md),
[ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)), those its own fill draws where the
blur leaves the texel of the mask at a device pixel. A wide blur makes the texel coarser
(`ShadowTile::texel_of`), and the tiles are cut for that texel, so its box stays inside a tile's reach.
A path the tiles refuse (a transform that leans its axes past ADR-0512's bound, a contour past its
limits) is tessellated once at the transform's scale into the segment
pool's recycled buffers, on the frame's budget. A frame that draws its fills from triangles
([ADR-0515](ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md))
still cuts its masks from tiles, whose pages it uploads with those of its shaded paths. The segment is
sealed so the shadow keeps its place in paint order. A chunk holding one is not kept by the recording
cache, as no chunk that opens a draw item of its own is.

### §2 Replay

The lowering of the frame plans a `ShadowTile`, each of whose reach, texel, sigma in texels
and tap radius is per axis: the shadow's bounds grown along each axis by its reach
(`ceil(3 sigma) + 1`) and cut by the attachment and the scissor, and padded by the reach again
up to what the blur reaches (and a texel more where that is coarser than a pixel), so every tap of a visible pixel lies in the tile or on a texel that is
zero. An axis whose sigma is above `MAX_SIGMA_TEXELS` (8) runs at a coarser texel, a whole number
of device pixels, as does a tile past the device's texture limit, so a pass takes at most 49 taps.
The pass across blurs at the x sigma and texel, the pass down at the y ones
(`each_axis_takes_its_own_sigma`, `a_wide_path_blur_samples_each_axis_at_its_own_texel`). On the
filter `RenderGraph`:

| Pass | Kind | Reads | Writes |
|---|---|---|---|
| mask | `Render2d` | the silhouette's tiles and their sheet, or its triangles | `R8Unorm` transient |
| blur across | `Filter` | mask | `R8Unorm` transient |
| blur down | `Filter` | blur across | the sheet the segment shows, a transient of the frame's format |

The shadows one segment shows take these passes together, their tiles side by side in a sheet
([ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md) §4).
The transients come from the layer pool and alias; the graph gives each write its load and
store. The tile holds premultiplied white times coverage. A quad of the segment around the shadow
shows it at the offset, tinted by the colour, under the recorded clip and scissor; `composite_group_texture`
draws one that a mask cuts, or that the blender cannot mix by its mode as coverage (ADR-0429 §4).

### §3 Pipelines

`PathShadowPipeline` (a mask of tiles, a mask of triangles and both blurs, four pipelines of two modules) is the entry
`DeferredPipeline::PathShadow` of the warm-up's list (ADR-0513 §4). A frame that
outruns the warm-up builds it through `PipelineDevice::on_frame` and counts it.

### Consequences

- Good, because a concave path casts the analytic instance's shadow: the same sigma, offset,
  alpha, and reach in every direction, so `DrawOp::Shadow`'s damage spread (3.5 elevations)
  covers it unchanged.
- Good, because the textures are a tile of what shows, one byte per texel for the two passes the
  composite does not read, and a wide blur costs a bounded number of taps.
- Good, because a warm frame allocates nothing and builds no pipeline: the buffers are recycled,
  the transients pooled, and the pipelines prebuilt.
- Bad, because the path shadows of a segment are three passes where the copies were one batch, and
  its chunk is recorded again each frame. No frame time has been measured on any device.
- Bad, because a path the tiles refuse, and one drawn without anti-aliasing, whose tiles have whole pixels,
  keep a mask of whole texels:
  below a sigma of about half a pixel its edge shows the pixel grid.
- Bad, because a tile past the device's texture limit has a texel wider than its tiles were cut for, and a
  pixel's box is held to a tile's reach (`pathHalfBox`): the edge there is that of a narrower box.
- Neutral, because the analytic instance blurs a shape by its convolution too
  ([ADR-0479](ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md)):
  a rectangle is the exact separable product on both routes, and a rounded corner differs by
  the bound that record measures.

### Confirmation

- `tests::path_shadow_readback::a_star_shadow_matches_a_gaussian_convolution_in_every_quadrant`:
  a ten-point star's shadow, read back, is within 3 levels of a convolution computed in the test in
  each quadrant, with a penumbra in each; the shifted copies fail it above and left of the star.
- `tests::path_shadow_readback::a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle`:
  at every pixel, corners included, the blurred rectangle matches the analytic one within 3 levels.
- `path_shadow_readback::a_narrow_blur_of_a_path_softens_its_exact_coverage`: under sigmas of 0.3, 0.7 and
  2 pixels, upright, turned, scaled and mirrored, a star is within 4 levels of 255 of its exact coverage
  blurred (a turn adds the 6% of ADR-0512 §4); `a_blur_style_mixes_with_the_exact_coverage` holds the
  other styles and `a_blurred_path_without_anti_aliasing_is_cut_from_whole_pixels` the other mask.
- `shape_shadow_readback::a_wide_path_blur_samples_each_axis_at_its_own_texel`: the tiles are cut for a
  coarser texel.
- `shader_tiles_readback::a_shaded_or_a_blurred_path_has_its_tiles_in_a_frame_of_triangles`.
- `replay::path_shadow::tests`: the tile's bounds, cut, refusal of non-finite input and coarser
  texel.
- `warm_frame_allocations` records a path shadow and asserts no allocation and no pipeline build;
  `building_every_deferred_pipeline_leaves_none_to_build` and the warm-up tests count the entry.

## Pros and cons of the options

### 1. Keep the shifted copies

- Good, because it is one tessellated batch and its chunk is kept by the recording cache.
- Bad, because it is not a blur: hard edges, no penumbra above or left, and an alpha and a reach
  the analytic instance does not share.

### 2. A tessellated umbra and penumbra mesh

- Good, because it is one draw of a mesh with no offscreen target, which Skia and Impeller choose
  for convex paths.
- Bad, because both stop at convexity: Impeller's `ShadowPathGeometry` refuses a non-convex path
  and its test expects the blur-filter fallback, and Skia blurs a concave path
  (`kConcaveBlurOnly_ShadowFlag`, "All else has failed, draw with blur"). Option 4 is needed for
  those paths either way; the mesh would be a second form for the convex ones.

### 3. Through the existing image filter

- Good, because it adds no pipeline: the layer, the blur and the composite exist.
- Bad, because the layer is the whole viewport in the target's format, four bytes per pixel for one
  channel of coverage, and the blur filter's pyramid answers for a large sigma with a different
  kernel from the analytic instance's Gaussian.

### 4. A coverage chain on the render graph

- Good, because it draws any path, its textures are a tile of one channel, and the graph owns their
  lifetime.
- Bad, because it adds three pipelines and four passes per shadow.

## More information

- Vello draws a blurred rounded rectangle analytically (`blurred_rounded_rect.rs`) and has no
  blurred arbitrary path; it is the analytic instance's counterpart, not this one's.
- The cost per shadow is a tile in three render passes, which it shares, and a quad over the shadow's visible
  part plus `2 × (ceil(3 sigma) + 1)` texels on each axis; no device has timed it.
