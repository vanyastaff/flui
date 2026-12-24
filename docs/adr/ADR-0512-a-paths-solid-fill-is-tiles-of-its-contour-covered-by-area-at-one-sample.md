# ADR-0512: A path's solid fill is tiles of its contour, covered by area at one sample

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §4 only (that a path fill is tessellated and draws in a four-sample pass, and that two fills
  drawn in one pass leave no seam, for a solid anti-aliased fill whose paint does not set
  `Paint::shares_edges`)
- **Related:** [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (the batch, the instance and the cache entry a fill's tiles reuse),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger that admits the pages),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (the list the tile pipelines are warmed from),
  [ADR-0482](ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)
  (what a four-sample pass costs where it remains)
- **Sources:** `zed-industries/gpui@c267f38 crates/gpui/src/path/winding.rs`;
  `linebender/vello@b14c41d vello_common/src/strip.rs`;
  `flutter/flutter@7cdce60 engine/src/flutter/impeller/entity/geometry/fill_path_geometry.cc`;
  Lengyel, [GPU-Centered Font Rendering Directly from Glyph Outlines](https://jcgt.org/published/0006/02/02/),
  JCGT 6(2), 2017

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

- An edge pixel holds the share of it the fill covers, on every backend, WebGL2 among them: no
  compute stage, no storage buffer, no read of a float texture back.
- A fill that moves, turns or zooms costs the CPU nothing; what is kept for it is bounded by the
  memory ledger.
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

## Decision

Chosen option: 6, with option 1 kept for what the tiles refuse and for a fill whose paint says it
shares edges (§5). It gives the best edge of the options that run at one sample, and it is the
only one whose work for a path is done once and kept through every transform of a scale.

### §1 A fill is cut once for its shape and its scale

Tile space is the path's own space times a power of two, the largest at which a device pixel is no
wider than a tile unit along either axis of the path (`TileScale::of`,
`record/path_tiles/contours.rs`), counted from the start of the path's first contour
(`contours::anchor`). A tile is four units a side. Curves are cut into straight pieces that lie
within a thirty-second of a unit of them, closer where the transform stretches the path.

The key of a fill's tiles is its fill rule, that scale and its commands from the anchor, in steps of
a 4096th of a tile unit (`ShapeFrom`, `record/path_cache.rs`). So a fill has one set of tiles for
every translation, turn and zoom inside a scale of two, and so have the copies of one shape drawn
at different places, whose paths differ by where they start. A path that draws before it moves
starts at the origin and is laid out from there. A draw is an instance of 40 bytes, the
`ResidentMeshDraw` of ADR-0466: the transform from tile space, with the anchor's place, and the
colour.

### §2 A tile holds the pieces in its reach, and a pixel is given the area of its box

`TileBinner::bin` (`record/path_tiles.rs`) lists for each tile the pieces within its reach, half a
unit and a sixty-fourth past its sides, and the winding of the reach's top left corner
(`TileVertex`, 16 bytes; a piece is one `Rgba32Float` texel). A stretch of cells with no piece that
the fill covers is one quad. The fragment stage of `shaders/path_tiles.wgsl` adds to that winding
the signed area each listed piece cuts from the pixel's box, which is the mean winding over the box,
and applies the fill rule to it: its magnitude clamped to one, or its distance from the nearest
even number.

The box is taken along the axes of the path. Where the path is neither turned nor sheared that is
the pixel, and the result is the share of the pixel the fill covers. Under a turn or an uneven
scale it is the box of the pixel's sides along those axes, and a pixel is off by a part of its
edge's slant: less than an eighth, a thirty-second in the mean. Where a contour crosses itself or
another inside one pixel the mean winding is not the mean of the rule, and that pixel is off by up
to its whole.

### §3 The tiles of the cache lie in pages the ledger admits

A tile key is an entry of `PathCache` beside the mesh entries, with the same age, eviction and
generation. Its vertices, indices and pieces lie in pages (`TilePages`,
`record/path_tiles/pages.rs`): buffers and a sheet of texels 1024 wide, each page twice the size of
the one before up to seven times, each a list of free spans. A fill is placed at record time, and
`PathCache::prepare_tiles` makes the pages and uploads what was placed before the frame's first
pass, under `MemoryLedger::admit`. The ledger's refusal refuses the frame with
`Error::PreparedResourceLimit`, as for every admitted resource (ADR-0461 §3), and the next frame
places and uploads again. An evicted fill gives its spans back, and a page left empty is dropped.
A fill the tiles refuse keeps an entry that says so, so that it is not cut again each frame.

### §4 Which fills are tiles, and how a pass draws them

`DrawBatcher::draw_path` draws a fill as tiles when its paint is a solid colour, anti-aliased, does
not set `Paint::shares_edges`, and blends in a mode `PipelineKey::for_tiles` has a key for: the
modes in which a pixel the fill does not cover keeps what it held (`CoverageClass::Absorbing`),
since the coverage of a tile is in its colour. `FillTiler::tiles` refuses a fill with no area, one
past the bounds of a grid, and a crowded one: more than eight pieces to a tile of its box, where a
pixel would add up more pieces than four samples cost (the letters of the table). What is refused,
a stroke, a gradient or an image over a path, a masked or aliased fill and a fill in another mode
are drawn as before.

A fill's batch is a `ResidentMeshBatch` whose `geometry` is `PathGeometry::Tiles`, in a run of its
own kind, `DrawRun::PathTiles`. That kind draws no tessellated edge
(`DrawSegment::run_draws_tessellated_edges`), so it opens no four-sample pass, and in a pass that
is at four samples for another draw its fragment covers every sample of a pixel alike. Batches of
one entry that follow each other in a run are one draw of their instances
(`ResidentMeshBatch::runs_on_into`). The pipelines are those of `ShapeGeometry::Tiles`, built from
the folded, dual-source and isolation assemblies every coverage shader has, with the sheet at group
3. `SrcOver`'s are built with the four-sample set, the other modes' are entries of the deferred
list (`DeferredPipeline::PathTiles`).

### §5 A fill that shares an edge says so

Two fills that meet along an edge each give a pixel of it their own share, and the second is
blended over the first: of the background, the product of what the two leave stays, at most a
quarter, in a line a pixel wide. At four samples the two fill the samples of the pixel between
them. `Paint::shares_edges` (`with_shared_edges`, `PaintBuilder::shares_edges`) keeps such a fill
on the triangles and the four samples of ADR-0454 §4: the slices of a chart, the regions of a map.
It is off by default.

### Consequences

- Good, because an edge pixel of a fill has 256 levels in place of five, on a device with no four
  samples as well.
- Good, because a warm frame of a fill uploads 40 bytes whatever its place, turn or zoom inside a
  scale of two, and copies of one shape are one entry and one draw: the list of twelve rows of
  `perf.rs` takes 4 draws in one pass with no copy, where it took 8 draws, two passes and two
  copies.
- Good, because a frame whose paths are all such fills holds no four-sample attachment, and the
  pass of shapes of 200 px and up takes 0.4 to 0.6 of the time on the two adapters of the table.
- Bad, because two fills that share an edge show a line of the background unless their paint says
  so, as they do in every renderer that covers by area at one sample.
- Bad, because the tiles of a fill of 900 px hold 157 kB, about fifty times its mesh, most of it
  the quads of covered cells; and a fill is cut in 100 to 600 microseconds at that size, against
  54 for the mesh.
- Bad, because a format has 15 more deferred pipelines with two blend sources and 18 with one.
- Bad, because fills of different shapes are a draw each, where triangles of several paths were
  one. The heavy scene of `perf.rs` takes 83 draws for 80.
- Neutral, because a frame that mixes such fills with strokes has one pass more: the fills at one
  sample over the target and the strokes at four over their rects (ADR-0482).

### Confirmation

- `a_fill_holds_the_share_of_each_pixel_it_covers` (`src/tests/path_tiles_readback.rs`) reads a
  triangle, a star under both fill rules and a circle with a hole against 256 samples a pixel;
  `a_turned_and_stretched_fill_stays_within_an_eighth_of_its_share` does under four transforms,
  and compares the fill with the one drawn from triangles.
- `one_set_of_tiles_serves_a_fill_moved_turned_and_zoomed` and
  `fills_that_differ_by_their_place_are_one_set_of_tiles_and_one_draw` (the same file) count the
  entries, the draws and the uploaded bytes; `a_shape_has_one_set_of_tiles_wherever_it_starts`
  (`record/path_cache.rs`) holds the key.
- `a_fill_is_tiles_under_the_modes_its_coverage_folds_into` and
  `a_stroke_and_a_crowded_fill_are_drawn_from_triangles` hold §4's route, and
  `every_blend_mode_covers_a_path_edge` (`src/tests/path_coverage_readback.rs`) the pixels of each
  mode. `every_run_kind_draws_in_a_four_sample_pass` draws the kind in a four-sample pass.
- `the_pages_of_tiles_are_charged_while_a_fill_lies_in_them`,
  `a_refused_page_of_tiles_refuses_the_frame_and_the_next_one_draws` and
  `a_kept_recording_draws_its_fills_as_tiles_until_one_is_evicted` hold §3, with the unit tests of
  `record/path_tiles/pages.rs`.
- `paths_that_meet_by_default_keep_at_most_a_quarter_of_the_background` and
  `paths_that_say_they_share_an_edge_leave_no_seam` (`path_coverage_readback.rs`) hold §5.
- `the_shader_and_the_binner_hold_the_same_constants`,
  `a_tile_adds_up_to_what_every_edge_of_the_path_does` and
  `the_area_of_a_pixel_is_the_mean_winding_of_its_points` (`record/path_tiles.rs`) hold §2 on the
  CPU, the last two against the shader's arithmetic written in Rust.
- `a_fills_tiles_are_deferred_under_each_mode_its_coverage_folds_into`
  (`replay/pipeline_deferred.rs`) counts the pipelines, and the warm-up tests build no pipeline in a
  warmed frame.

## Pros and cons of the options

### 1. Triangles at four samples

- Good, because two fills that share an edge fill its pixels between them, and a pixel costs one
  fragment whatever the path.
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
- Bad, because the cells are in device pixels, so a path is binned again when it moves by a part of
  a pixel, turns or zooms; and the winding of a pixel is put together from two rays, which is not
  the area of the pixel.

### 5. Slug's bands

- Good, because a glyph's outline is kept once for every size.
- Bad, because a band lists every curve that crosses it, so a pixel of a wide path reads many; it
  is made for glyphs, whose bands are short. It may return for a glyph too large for the atlas.

### 6. Tiles in the path's own space

- Good and bad as the consequences say.

### 7. Tiles with a mask of samples

- Good, because fills that share an edge would need no triangles, and the choice of §5 would go.
- Bad, because it draws in a four-sample pass again, with its attachment, and a device or a format
  without four samples has none. It is the way to drop `lyon` for fills, when strokes are tiles too.

## More information

The measurements are of one run on each adapter, of a bench that drew the tiles without the
engine's clip and blend assemblies. The engine's own frames are counted by `tests/perf.rs`, and
[gaps](../gaps.md#a-paths-fill-as-tiles-what-is-left) lists what the route does not do yet: strokes,
gradients and shadows of a path, the modes outside §4, small crowded shapes, one draw for fills of
different shapes, the exact box under a turn, and the memory of covered cells. The decision is read
again when strokes are tiles: option 7 then decides whether `lyon` goes.
