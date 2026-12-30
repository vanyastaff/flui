# ADR-0512: A path's solid fill is tiles of its contour, covered by area at one sample

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-30: tile space leans with the path, and a path too wide for a grid has coarser
  tiles (§1, §2); a mode mixed with a copy takes tiles (§4);
  2026-12-28: a fill without anti-aliasing is tiles of whole pixels (§2, §4);
  2026-12-28: §4 names the paints under which a path made as one shape is that shape;
  2026-12-24: the pipelines of the tiles are placed in the warm-up's lists (ADR-0513 §4); the
  pages of §3 are shelves the meshes of ADR-0466 use too, and a long buffer is a page of its own.
- **Supersedes:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §4 only, and only for the fills §4 below draws as tiles: that such a fill is tessellated and
  draws in a four-sample pass, and that two of them drawn in one pass leave no seam. Every other
  path, a fill the tiles refuse among them, keeps ADR-0454 §4.
- **Superseded-by:** [ADR-0515](ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md)
  for §4 only, and only for two of its rules: the refusal of a crowded fill, and that a fill the
  tiles take is drawn as tiles whatever else its frame draws
- **Superseded-by:** [ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)
  for §4 only, and only for the stroke among what it lists as drawn as before
- **Superseded-by:** [ADR-0522](ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)
  for §4 only, and only for a gradient over a path among what it lists as drawn as before
- **Superseded-by:** [ADR-0527](ADR-0527-a-blend-mode-is-a-factor-of-the-source-and-a-weight-of-what-is-under-it.md)
  for §4 only, and only for the modes a fill is tiles under: `PipelineKey::for_tiles` has a key for more of them
- **Superseded-by:** [ADR-0555](ADR-0555-a-path-filled-by-an-image-or-a-program-is-the-tiles-a-solid-one-is.md)
  for §4 only, and only for an image over a path among what it lists as drawn as before
- **Related:** [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (the batch, the instance and the cache entry a fill's tiles reuse),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger that admits the pages),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (the list the tile pipelines are warmed from),
  [ADR-0482](ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)
  (what a four-sample pass costs where it remains),
  [ADR-0499](ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md)
  (coverage cut on the CPU, which option 9 would reuse)
- **Sources:** `zed-industries/gpui@c267f38 crates/gpui/src/path/winding.rs`;
  `linebender/vello@b14c41d vello_common/src/strip.rs`;
  `flutter/flutter@7cdce60 engine/src/flutter/impeller/entity/geometry/fill_path_geometry.cc`;
  Lengyel, [GPU-Centered Font Rendering Directly from Glyph Outlines](https://jcgt.org/published/0006/02/02/),
  JCGT 6(2), 2017;
  `raphlinus/font-rs@297f749 src/accumulate.rs` (the accumulation of signed area that option 8
  names)

## Context and problem statement

A path fill was cut into triangles by `lyon` for each scale it was drawn at and smoothed by a pass
at four samples ([ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)).
An edge pixel has five levels and is off by up to an eighth. The pass takes an attachment of four
times its pixels, a resolve and, where it loads, a seed copy. A path that zooms is cut again at
every step of scale, and a format or a device without four samples draws its edges aliased.

GPU time of the pass at 1920x1080 on two adapters of one Windows machine, Direct3D 12, microseconds,
median of 30 frames. The mesh at four samples is drawn into a whole-window attachment; the engine
bounds that pass to the rects of its edges (ADR-0482), so a sparse scene costs it less than here.

| Scene | RTX 3070 Ti: tiles | mesh, four samples | UHD 770: tiles | mesh, four samples |
|---|---|---|---|---|
| 384 icons of 24 px | 32 | 31 | 554 | 811 |
| 40 shapes of 200 px | 24 | 38 | 427 | 915 |
| 6 shapes of 900 px | 29 | 47 | 445 | 1143 |
| 2400 letters of 14 px | 153 | 62 | 3411 | 1249 |
| 9600 letters of 10 px | 347 | 124 | 9220 | 2093 |

How is a fill smoothed by what it covers of a pixel, at one sample, without a mesh for each scale?

## Decision drivers

- An edge pixel holds the share of it the fill covers, with what every backend has, WebGL2 among
  them: no compute stage, no storage buffer, no read of a float texture back, no draw that adds a
  base vertex.
- A fill that moves, turns or zooms costs the CPU nothing; what is kept for it is bounded by the
  memory ledger, and what cutting it costs is bounded before it is spent.
- A fill draws in its target's pass, in paint order, and joins the draws beside it: no pass a path.
- What the route costs more than four samples is not drawn by it.
- Fills that share an edge can be drawn without a line of the background between them.

## Considered options

1. Triangles at four samples (the state before, and Impeller's fill).
2. A fan and a fringe of one pixel for convex paths, option 1 for the rest.
3. Strips of coverage cut on the CPU in device space each frame (Vello's sparse strips).
4. Curves binned into cells in device space, and the winding at each pixel from rays (GPUI, after
   Slug).
5. Slug's bands over a glyph's outline in its own space.
6. Tiles of the contour in the path's own space at a scale of two, and the exact area of a pixel's
   box.
7. Option 6 drawn into a four-sample pass with a mask of the samples a fill covers.
8. Signed area added up into a mask on the GPU, a pass a path or a batch, then drawn through the
   mask (font-rs, Pathfinder).
9. A mask of coverage cut on the CPU for each small shape and kept in an atlas, as a glyph is.

## Decision

Chosen option: 6, with option 1 kept for what the tiles refuse and for a fill whose paint says it
shares edges (§5). It gives the best edge of the options that run at one sample in the target's
own pass, and it is the only one whose work for a path is done once and kept through every
transform of a scale.

### §1 A fill is cut once for its shape and its scale

Tile space is the path's own space times a power of two, the largest at which a device pixel is no
wider than a tile unit along either axis of the path (`TileScale::of`,
`record/path_tiles/contours.rs`), counted from the start of the path's first contour
(`contours::anchor`). A tile is four units a side. A path whose grid would have more than 2^20 tiles, some
4100 units a side, is cut with units twice as wide, and again up to four times (`MAX_COARSER`): a pixel's box is a
smaller part of its tile then, so the edge is the same and a pixel adds up more pieces.

Where the transform leans the path's axes past §2's bound, tile space leans too: along the shorter axis, as the
transform draws them, it is sheared by a multiple of 1/1024 that brings the two back near a right angle (`Lean`). The
steps are coarse, a quarter to a half of how far the shorter axis stands off the longer, so a lean in motion keeps its
tiles for a while. Curves are cut into straight pieces that lie
within a thirty-second of a unit of them, closer where the transform stretches the path.

The key of a fill's tiles is its fill rule, that scale, the lean with it, and its commands from the anchor, in steps of
a 4096th of a tile unit, finer by what the scale stretches a unit: under a 2000th of a device pixel
(`ShapeFrom`, `record/path_cache.rs`). So a fill has one set of tiles for every translation, turn
and zoom inside a scale of two, and so have the copies of one shape drawn at different places,
whose paths differ by where they start. A path that draws before it moves starts at the origin and
is laid out from there. A draw is an instance of 40 bytes, the `ResidentMeshDraw` of ADR-0466: the
transform from tile space, with the anchor's place, and the colour.

### §2 A tile holds the pieces in its reach, and a pixel is given the area of its box

`TileBinner::bin` (`record/path_tiles.rs`) lists for each tile the pieces within its reach, half a
unit and a sixty-fourth past its sides, and the winding of the reach's top left corner
(`TileVertex`, 16 bytes; a piece is one `Rgba32Float` texel). A stretch of cells with no piece that
the fill covers is one quad. The fragment stage of `shaders/include/path_coverage.wgsl` adds to that winding
the signed area each listed piece cuts from the pixel's box, which is the mean winding over the box,
and applies the fill rule to it: its magnitude clamped to one, or its distance from the nearest
even number.

The box is taken along the axes of tile space, which are the path's but under a wide lean, as long along each as the pixel reaches. Under a
translation, a mirror and a scale along the path's axes it is the pixel, and the result is the share
of the pixel the fill covers. Under a turn it is the pixel turned with the path: the same area, and
a pixel off by 6 % at most, 2 % in the mean (measured at 45 degrees). Where the transform leans the
path's axes from a right angle, by a shear or by a turn under an uneven scale, the box is a rhombus
wider than the pixel. Up to 30 degrees (`MAX_LEAN`) a pixel stays within an eighth of its share; past that
tile space leans with the path (§1), which leaves less than 30 degrees of any lean. A shader takes a point of tile
space back to the path's by the same shear (`shaders/include/path_lean.wgsl`).

Where a contour crosses itself or another inside one pixel the mean winding is not the mean of the
rule, and that pixel is off by up to its whole.

A path without anti-aliasing has tiles of its own entry, whose vertices say that its pixels are whole
(`HARD`, the last bit of the first word). The same sum is taken over a box 1/64 of the pixel's, and the
pixel is the fill's where the box is half covered or more: a point, in effect, but wider than the 1/256 of a
pixel a rasterizer places a tile's corners to, so the tiles along a side answer alike. The box stands
1/64 of a pixel right of the centre and 0.3 of that below it, on no line through two centres, so of two such
paths that meet along a line through centres one has each pixel, and neither a gap nor a darker line is
left. In a pass at four samples every tile a pixel touches answers for that one point, which its reach
holds, so the pixel stays whole.

### §3 The tiles of the cache lie in pages the ledger admits

A tile key is an entry of `PathCache` beside the mesh entries, with the same age, eviction and
generation. Its vertices, indices and pieces lie in pages (`TilePages`,
`record/path_tiles/pages.rs`, over the shelves of `record/gpu_pages.rs`, which the meshes of ADR-0466
use too): buffers and a sheet of texels 1024 wide, each page twice the size of the one before up to
seven times, each a list of free spans. Vertices or indices longer than the largest of these take a
buffer of their own, up to 32 MiB. A fill is placed at record time, its
indices counted from the start of its page, and `PathCache::prepare_tiles` makes the pages and
uploads what was placed before the frame's first pass, under `MemoryLedger::admit`. The ledger's
refusal refuses the frame with `Error::PreparedResourceLimit`, as for every admitted resource
(ADR-0461 §3), and the next frame places and uploads again. An evicted fill gives its spans back,
and a page left empty is dropped. A kept recording draws a fill only while its entry has the
generation it recorded. A fill the tiles refuse keeps an entry that says so, so that it is not cut
again each frame.

### §4 Which fills are tiles, and how a pass draws them

`DrawBatcher::draw_path` draws a fill as tiles when its paint is a solid colour, does
not set `Paint::shares_edges` or asks for no anti-aliasing, and blends in a mode
`PipelineKey::for_tiles` has a key for, or, in a colour, one that is mixed with a copy of what is under it. The
coverage of a tile is in its colour, so those are the modes in which a pixel the fill does not cover
keeps what it held (`CoverageClass::Absorbing`), and on a device with two blend sources each mode of
ADR-0527 §1 but `Plus`. A mode the device does not draw in place mixes the copy with the shape as `SrcOver` drew it
onto nothing (`DrawItem::AdvancedShape`), and that shape is tiles in a pass at one sample. `Plus`, and on a
device with one source the modes that change a pixel the fill does not cover, are drawn from triangles at four
samples in the pass of their neighbours: each sample is clamped or replaced by itself, which is exact, where
tiles would take a copy and two passes a path. A path made as a rectangle, an oval or a rounded shape is drawn as that shape
under every paint but a smooth fill that sets `Paint::shares_edges`, and never comes to the tiles as a
path (`FramePainter::draw_path`).

The tiles refuse:

- a transform that is not finite, leaves the path no area, leans its axes to within a thousandth of a line, or stretches it
  more than 2^11 times along one axis over the other;
- a path with a point that is not finite or lies past 2^20 tile units, with a control point
  that is not finite, with
  more than 2^18 edges or a grid of more than 2^20 of the widest tiles, and a tile with more than 65,535 pieces;
- a crowded fill, one that lists more than eight pieces to a tile of its box or more than the
  largest sheet holds (262,144): there a pixel would add up more pieces than four samples cost,
  as the letters of the table do. The listing stops at that count, so the work of a refusal is
  bounded by it;
- a fill with no area.

What is refused, a masked fill and a fill in another mode are drawn as
before. A stroke is the tiles of its outline (ADR-0520); a gradient (ADR-0522), an image and a program
(ADR-0555) colour tiles.

A path without anti-aliasing stays tiles in a frame ADR-0515 draws from triangles, whose four samples would
soften it (`PathGeometry::HardTiles`). A stroke of it thinner than a pixel would miss pixels at its own
width, so it is drawn a pixel wide and as much fainter, by the rule ADR-0454 §5 has for triangles.

A fill's batch is a `ResidentMeshBatch` whose `geometry` is `PathGeometry::Tiles` or `HardTiles`, in a run of its
own kind, `DrawRun::PathTiles`. That kind draws no tessellated edge
(`DrawSegment::run_draws_tessellated_edges`), so it opens no four-sample pass, and a pass bounded
to the rects of its edges (ADR-0482) draws the tiles at one sample over the target. In a pass that
is at four samples for another draw, a pixel a side of a tile splits is drawn by each tile for the
samples it covers: the tile that holds the pixel's centre gives the pixel's box, and the other,
past whose reach that box runs, the box of its own nearest point. Where a contour runs within a
pixel of such a pixel it is off by up to a fifth, half the samples by 0.4 of a pixel (0.17 is the
worst found); farther from the contour it is whole or empty.

Batches of one entry that follow each other in a run under one scissor and one clip are one draw of
their instances (`ResidentMeshBatch::runs_on_into`). The pipelines are those of
`ShapeGeometry::Tiles`, built from the folded, dual-source and isolation assemblies every coverage
shader has, with the sheet at group 3. The one-sample `SrcOver` pipeline is among the likely ones a
window's first frame draws with, the others are in the rest of the warm-up's list
(`DeferredPipeline::Shape(ShapeGeometry::Tiles, …)`, ADR-0513 §4).

### §5 A fill that shares an edge says so

Two fills that meet along an edge each give a pixel of it their own share, and the second is
blended over the first: of the background, the product of what the two leave stays, at most a
quarter, in a line a pixel wide. At four samples the two fill the samples of the pixel between
them. `Paint::shares_edges` (`with_shared_edges`, `PaintBuilder::shares_edges`), set on each of
the fills that meet, keeps such a fill on the triangles and the four samples of ADR-0454 §4: the
slices of a chart, the regions of a map. A path made as a shape is drawn as a path then, since
the shape's instance covers an edge at one sample as a tile does. The flag is off by default, and
where a pass cannot take four samples (ADR-0454 §3) such a fill has an aliased edge.

### Consequences

- Good, because an edge pixel of a fill has 256 levels in place of five, on a device with no four
  samples as well.
- Good, because a warm frame of a fill uploads 40 bytes whatever its place, turn or zoom inside a
  scale of two, and copies of one shape are one entry and one draw: the list of twelve rows of
  `perf.rs` (`mixed_list_frame`) takes 4 draws in one pass with no copy, where it took 8 draws, two
  passes and two copies.
- Good, because a frame whose paths are all such fills holds no four-sample attachment, and the
  pass of shapes of 200 px and up takes 0.4 to 0.6 of the time on the two adapters of the table.
- Bad, because two fills that share an edge show a line of the background unless their paint says
  so, as they do in every renderer that covers by area at one sample.
- Bad, because the tiles of a fill of 900 px hold 157 kB, about fifty times its mesh, most of it
  the quads of covered cells; and a fill is cut in 100 to 600 microseconds at that size, against
  54 for the mesh.
- Bad, because a format has 15 more deferred pipelines with two blend sources and 18 with one.
- Bad, because fills of different shapes are a draw each, where triangles of several paths were
  one, and a frame that mixes such fills with paths drawn from triangles draws the fills at one
  sample over the target and the others at four over their rects.
- Bad, because the edge of a fill depends on its transform: exact where the path's axes lie along
  the device's, within 6 % under a turn, and within an eighth under a lean. In a pass that is at four samples for another draw, a pixel
  on a tile's side beside the contour is off by up to a fifth.

### Confirmation

- `a_fill_holds_the_share_of_each_pixel_it_covers` (`src/tests/path_tiles_readback.rs`) reads a
  triangle, a star under both fill rules and a circle with a hole against 256 samples a pixel;
  `a_turned_and_stretched_fill_stays_within_an_eighth_of_its_share` does under four transforms,
  and compares the fill with the one drawn from triangles;
  `a_leaned_fill_stays_within_an_eighth_of_its_share` holds §2's bound under leans that leave 28 degrees and more between the
  axes, `any_lean_leaves_tile_space_near_a_right_angle` (`record/path_tiles/contours.rs`) works them out to a degree, and `a_fill_of_twelve_thousand_pixels_keeps_its_smooth_edge` the coarser tiles of §1.
- `a_path_without_anti_aliasing_is_whole_pixels_whatever_its_frame_draws`,
  `of_two_hard_paths_that_meet_through_centres_one_has_the_pixel` and
  `a_hard_stroke_thinner_than_a_pixel_has_no_gaps` (`src/tests/hard_tiles_readback.rs`) hold what a paint
  without anti-aliasing draws.
- `one_set_of_tiles_serves_a_fill_moved_turned_and_zoomed` and
  `fills_that_differ_by_their_place_are_one_set_of_tiles_and_one_draw` (the same file) count the
  entries, the draws and the uploaded bytes; `a_shape_has_one_set_of_tiles_wherever_it_starts`
  and `fills_a_stretch_tells_apart_have_tiles_of_their_own` (`record/path_cache.rs`) hold the key.
- `a_fill_is_tiles_under_the_modes_that_keep_what_it_does_not_cover`,
  `a_path_the_tiles_refuse_is_drawn_from_triangles` and
  `a_shape_that_shares_its_edges_is_drawn_from_triangles` hold §4's route, and
  `every_blend_mode_covers_a_path_edge` (`src/tests/path_coverage_readback.rs`) the pixels of each
  mode. `a_path_no_tile_can_hold_is_refused` (`record/path_tiles.rs`) and
  `a_curve_bent_by_no_number_is_refused` (`record/path_tiles/contours.rs`) hold the refusals and
  where the listing stops.
- `a_fill_in_a_four_sample_pass_keeps_its_share_across_the_sides_of_its_tiles` and
  `every_run_kind_draws_in_a_four_sample_pass` draw the kind in a four-sample pass; the case of
  tiles in `edge_rects_give_the_pixels_of_a_whole_target_pass` draws it under and beside a rect;
  `a_partial_frame_keeps_the_pixels_outside_its_rects` draws it in a partial frame.
- `fills_of_two_shapes_each_draw_their_own_tiles`,
  `fills_of_one_shape_under_different_scissors_are_separate_draws` and
  `a_layer_is_sized_to_the_fills_drawn_into_it_as_tiles` hold the draws of §4.
- `the_pages_of_tiles_are_charged_while_a_fill_lies_in_them`,
  `a_refused_page_of_tiles_refuses_the_frame_and_the_next_one_draws` and
  `a_kept_recording_draws_its_fills_as_tiles_until_one_is_evicted` hold §3, with the unit tests of
  `record/path_tiles/pages.rs` and `record/gpu_pages.rs` and the pages in the scene of
  `ledger_gpu_bytes_match_wgpu_internal_counters_within_five_percent`.
- `paths_that_meet_by_default_keep_at_most_a_quarter_of_the_background` and
  `paths_that_say_they_share_an_edge_leave_no_seam` (`path_coverage_readback.rs`) hold §5.
- `the_shader_and_the_binner_hold_the_same_constants`,
  `a_tile_adds_up_to_what_every_edge_of_the_path_does` and
  `the_area_of_a_pixel_is_the_mean_winding_of_its_points` (`record/path_tiles.rs`) hold §2 on the
  CPU, the last two against the shader's arithmetic written in Rust.
- `a_fills_tiles_are_listed_under_each_mode_their_coverage_is_exact_under`
  (`replay/pipeline_deferred.rs`) counts the pipelines, and the warm-up tests build no pipeline in a
  warmed frame.

## Pros and cons of the options

### 1. Triangles at four samples

- Good, because two fills that share an edge fill its pixels between them, a pixel costs one
  fragment whatever the path, and the edge is the same under every transform.
- Bad, because of the five levels, the attachment, the resolve and the mesh for each scale named
  above. Impeller pays the same and adds a stencil pass for a path that is not convex.

### 2. A fan and a fringe for convex paths

- Good, because a convex fill is a few triangles at one sample.
- Bad, because the fringe is a pixel wide in device space, so it is cut again for every scale and
  turn; a concave path keeps option 1 with its pass; and two routes give a shape two edges.

### 3. Strips of coverage cut on the CPU

- Good, because the coverage is exact in device space under any transform, and the GPU only copies
  it.
- Bad, because every edge pixel of every path is worked out on the CPU in each frame it moves in,
  and uploaded. Vello spreads that over threads; FLUI's frame path has one.

### 4. Curves binned in device space

- Good, because it is the nearest to the choice: GPUI lists the curves near each cell and a corner's
  winding, and keeps quadratic curves, so a curve is a record where the choice has several pieces.
  Its cells are in device pixels, so no transform leans a pixel's box.
- Bad, because a path is binned again when it moves by a part of a pixel, turns or zooms; and the
  winding of a pixel is put together from two rays, which is not the area of the pixel.

### 5. Slug's bands

- Good, because a glyph's outline is kept once for every size.
- Bad, because a band lists every curve that crosses it, so a pixel of a wide path reads many; it
  is made for glyphs, whose bands are short. It may return for a glyph too large for the atlas.

### 6. Tiles in the path's own space

- Good and bad as the consequences say.

### 7. Tiles with a mask of samples

- Good, because fills that share an edge would need no triangles, and the choice of §5 would go.
- Bad, because it draws in a four-sample pass again, with its attachment, and a device or a format
  without four samples has none. It is the way to drop `lyon` for fills, now that strokes are tiles too (ADR-0520).

### 8. Signed area added up into a mask on the GPU

- Good, because a pixel costs the edges that cross it and no list is read: the crowded letters of
  the table are its best case.
- Bad, because the sum needs a float target and a pass of its own before the path is drawn, so a
  path is two passes or the paths of a frame share an atlas pass out of paint order; WebGL2
  renders to a float target only with an extension.

### 9. A mask cut on the CPU for each small shape

- Good, because a small crowded shape, a letter drawn as a path or an icon of 24 px, is one quad
  and one texel a pixel, which is what the glyph atlas does for text and ADR-0499 for a clip.
- Bad, because the mask is of one size and one place on the pixel grid: a zoom or a turn cuts it
  again, and a large fill is its whole area in texels. It answers the fills this decision refuses
  as crowded and none of the others, so it is a later addition beside the tiles, not in their place.

## More information

The measurements are of one run on each adapter, of a bench that drew the tiles without the
engine's clip and blend assemblies; it is not in the repository. The engine's own frames are
counted by `tests/perf.rs`, and [gaps](../gaps.md#a-path-as-tiles-what-is-left) lists what
the route does not do yet: the modes outside §4, small
crowded shapes, one draw for fills of different shapes, the pixel's own box under a turn and a
lean, the memory of covered cells, and the runs owed on other backends. Option 7 decides whether
`lyon` leaves the engine.
