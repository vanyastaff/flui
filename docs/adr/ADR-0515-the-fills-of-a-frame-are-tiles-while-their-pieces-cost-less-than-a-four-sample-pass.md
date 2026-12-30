# ADR-0515: The fills of a frame are tiles while their pieces cost less than a four-sample pass

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-24 (§2: triangles cut in an earlier frame stay on the GPU from 16 vertices on, where
  only those of 256 did)
- **Revised:** 2026-12-24 (an image over a path is named no more among the draws at four samples: it has always been at one)
- **Revised:** 2026-12-28 (§2: a path without anti-aliasing, and one in an image or a program, keep their tiles in a frame of triangles, ADR-0512 §4,
  ADR-0555 §4)
- **Revised:** 2026-12-30 (§1: a piece of doubled tiles is priced by the pixels that add it up, and paths mixed with a copy are
  not counted; §2: those keep their tiles too)
- **Supersedes:** [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
  §4 only (that a fill of more than eight pieces to a tile of its box is refused, and that a fill
  the tiles take is drawn as tiles whatever else its frame draws)
- **Related:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (the pass the other route draws in),
  [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (the instance a fill is drawn by then),
  [ADR-0482](ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)
  (what the pass costs)
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the recordings kept between frames),
  [ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)
  (strokes, which are weighed and drawn with the fills)

## Context and problem statement

A solid fill of a path is drawn as tiles of its contour at one sample (ADR-0512). Tiles are dear
where a pixel adds up many pieces, so ADR-0512 refused a fill by itself: one that listed more than
eight pieces to a tile of its box was drawn from triangles in a four-sample pass.

GPU time of a whole frame at 1920x1080 through the engine, in microseconds, median of 120 frames, with
every fill as tiles and with every fill from triangles; the pieces are those the frame's tiles list:

| Scene | pieces | UHD 770, D3D12: tiles | triangles | RTX 3070 Ti, D3D12: tiles | triangles |
|---|---|---|---|---|---|
| 384 icons of 16 px, six shapes | 42,432 | 1214 | 2102 | 121 | 239 |
| 384 icons of 24 px | 51,520 | 1405 | 2145 | 138 | 251 |
| 384 icons of 48 px | 89,280 | 2010 | 2321 | 196 | 305 |
| 144 shapes of 100 px | 56,304 | 1742 | 2294 | 127 | 222 |
| 480 letters of 56 px | 157,440 | 2926 | 2594 | 134 | 263 |
| 960 letters of 40 px | 235,200 | 3864 | 2862 | 180 | 352 |
| 2400 letters of 10 px | 273,600 | 3422 | 2588 | 286 | 504 |
| 2400 letters of 20 px | 436,800 | 5956 | 3024 | 313 | 584 |

The bound of one fill is wrong both ways. It refused one of the six icons of 16 px, and the frame
paid for its tiles and for a four-sample pass: 2359 microseconds, more than either route alone. And
it let the letters of 40 and 56 px through, each within the bound, which together cost the UHD 770
more than the pass.

Which fills of a frame are drawn as tiles?

## Decision drivers

- A frame does not pay for both routes for the sake of a few fills.
- The slowest GPU the engine is measured on decides: there a route taken wrongly costs milliseconds,
  on a fast one tenths.
- The same scene drawn whole gives the same image: what came before it, or how long a GPU took, does
  not choose its route. Golden images and a replayed scene depend on it. A frame that redraws a part
  of an image leaves no trace of where the part ends.
- A recording kept between frames stays valid whichever way a frame draws it.

## Considered options

1. A bound for each fill (the state before).
2. The sum of the pieces the frame's tiles list, compared with what a four-sample pass over the
   fills costs, once the frame is recorded; past it all its fills are drawn from triangles.
3. The same sum kept while recording: fills are tiles until it passes the bound.
4. The sum, or the measured GPU time, of the frame before.
5. Smaller tiles for a crowded fill, so that a pixel adds up fewer pieces.

## Decision

Chosen option: 2. The cost of the tiles is a sum over the frame, and the cost they save is one pass
for the frame, so the two are compared where both are known.

### §1 The bound is a piece for each twenty pixels of the pass the fills would open

On the UHD 770 a listed piece takes 10 to 15 nanoseconds in every scene measured, whatever the shape,
its size and its turn, and a four-sample pass over 1920 by 1080 pixels with its resolve takes 1.35 ms
in Direct3D 12 and 1.0 ms in Vulkan: 108 and 87 thousand pieces, a piece for each 19 and 24 pixels.
The bound is one piece for each twenty pixels (`PIXELS_A_PIECE`, `record/batches/frame_fills.rs`).

The pixels are those ADR-0482 prices a pass at: the rect around all the fills where its cost is below
the target's, else the whole target (`EdgePolicy::price`). So the fills of one dense paragraph are
compared with a pass over the paragraph on a GPU that shares the system's memory, and with a pass over
the window on one whose passes are dear. A layer, a filter's input and a surface of a 3D scene are
targets of their own and would each open a pass, so each is priced by its own fills and size, and the
bound of the frame is the sum.

A frame whose tiles list at most 16,384 pieces draws tiles whatever the pass would cost
(`PIECES_AT_LEAST`): that is 0.2 ms on the UHD 770, which 256 levels at an edge in place of five are
worth.

The sum is of the pieces of each fill's tiles, once for each copy drawn, a copy counted by the part of
its box that its scissor and its target leave (`DrawSegment::visit_copies_on`). A path too wide for a grid has
tiles doubled up to four times (ADR-0512 §1), and each doubling has four times the pixels add up a tile's pieces, so
each counts as four (`PathCache::tile_cost`). A path mixed with a copy of what is under it is drawn apart in passes
of its own (ADR-0512 §4) and saves none of the frame's, so its pieces are not counted.

### §2 The frame is settled between its record and its joins

`DrawBatcher::draw_path` records each fill the tiles take as tiles. `DrawBatcher::settle_fills` runs
in `FramePainter::render_with_load` when the frame is recorded whole, over every segment, those of
layers, filters and 3D surfaces included, and before the runs are joined. Under the bound it changes
nothing. Past it, it makes each run of tiles a run of meshes, but for the tiles of paths without
anti-aliasing, whose pixels are whole (ADR-0512 §4): their pieces are not counted either.

The triangles of a fill belong to the entry that holds its tiles and lie in the same space, from the
fill's anchor in tile units. A draw therefore changes its route and nothing else: the instances, the
order and the generation stay, copies of one shape stay one draw, and a copy near the origin does not
take the rounding of a far one that was drawn first. They are flattened for the largest scale of the
entry's octave, so each scale of it has a finer curve than its own mesh would have. The sheets of the
tiles are not asked for in such a frame, but for those, the ones an image or a program shades (ADR-0555 §4) and those mixed with a copy (ADR-0512 §4): what
waits for the rest is counted as memory the cache holds, and goes with its entry.

A fill whose copies come to 256 vertices, or one in a gradient (ADR-0522 §4), is drawn by instance
from the GPU at once, without the wait of ADR-0466. A fill an earlier frame cut is moved there from 16
vertices on, its copies counted (`REUSED_MESH_VERTICES`), and stays while its entry does: a scene of
hundreds of shapes, no two alike, uploads its triangles in the second frame and 40 bytes a copy from
the third on. What is left, small or drawn for the first time, is placed on the CPU, and neighbours of
it are one draw.

The step is all or nothing. A frame stays tiles when `lyon` fails on one of its fills, when the memory
ledger has no room for all the meshes that are to be drawn by instance, and when the device has no four samples for the
format of its target. A pass that is refused its attachment later, at replay, draws these triangles at
one sample, as it draws every tessellated edge (ADR-0454).

A kept recording was taken before that step, so it holds tiles, and each frame it is spliced into
decides for itself.

A partial frame records only what its damage reaches, so its sum says nothing of the scene, and its
fills lie beside pixels it leaves alone. It draws them by the route of the image it redraws a part of
(`FillRoute`): `RetainedTarget::commit` keeps the route with the image, and `FrameProtocol::run` hands
it to the painter (`FramePainter::follow_fills`). A scene that passes the bound in partial frames
changes its route with the next frame that draws the whole image.

A partial frame whose triangles cannot be had, because `lyon` fails or the ledger has no room, draws tiles into an
image of triangles: its edges have finer levels than those beside it until the next whole frame.

### §3 A fill is refused only for what a sheet cannot hold

The rule of eight pieces a tile goes. The tiles refuse a fill of more than 262,144 pieces, the
capacity of the largest sheet, and cutting stops there.

### Consequences

- Good, because the fills of a frame open a four-sample pass or are tiles, not both: the icons of
  16 px take 1214 microseconds on the UHD 770 in place of 2359.
- Good, because a scene whose tiles list more than the bound costs the UHD 770 the pass it cost
  before ADR-0512, 0.3 to 2.9 ms less than its tiles in the scenes of letters.
- Good, because a warm frame of 384 icons, no two alike, takes 0.21 ms of the processor on the UHD 770
  in Direct3D 12 and 0.12 ms on the RTX 3070 Ti, where placing them anew took 1.39 and 1.18 ms, and
  uploads 15 KB, not 2.4 MB. A bound of 64 vertices took 0.32 and 0.19 ms there, one of a single vertex
  0.17 and 0.12 ms, but it would make a draw of every wedge and rectangle.
- Good, because the route is a function of the content and size of the frame that drew the image whole.
- Bad, because on a fast GPU, whose tiles stay ahead for longer, a frame past the bound is drawn the
  slower way: 0.13 to 0.27 ms more on the RTX 3070 Ti in the scenes of letters. The adapter that
  decides loses 1 to 3 ms by the other choice.
- Bad, because a scene that grows past the bound changes the edges of all its fills between two
  frames, from 256 levels to five, and back as it shrinks. A margin that keeps a scene on its route
  would make the image depend on the frames before.
- Bad, because a frame past the bound has cut the tiles it does not draw, once for each shape, and
  holds triangles beside them.
- Bad, because a frame with another draw at four samples, as an advanced blend is, has that pass anyway, and its
  tiles are weighed as if they saved it. Taking that into account would change the edges of every
  icon while such a draw is on screen.
- Neutral, because a fill of a few pixels with many edges is tiles in a small frame, exact at a cost
  below that of a pass.

### Confirmation

- `a_frame_draws_its_fills_one_way` (`src/tests/frame_fills_readback.rs`) draws a frame under the
  bound, with no four-sample pass, and one past it, whose image is compared with the same fills
  recorded as meshes, under a turn and an uneven scale, a fill of three pieces among them; the frame
  after is tiles again, bit for bit.
- `fills_from_triangles_are_few_draws` holds the draws and the uploaded bytes of a warm frame past the
  bound, 256 copies of one shape and 40 shapes drawn once in two draws, and
  `a_copy_near_the_origin_is_not_drawn_from_a_far_ones_rounding` the space of §2.
- `shapes_drawn_again_come_from_the_gpu` holds that 200 shapes drawn once each upload their instances
  and nothing else from the third frame on, and that the image does not change as they move to the GPU.
- `a_shape_is_kept_on_the_gpu_from_sixteen_vertices_on` holds the bound, for one copy and for two.
- `a_fill_out_of_sight_does_not_count` holds the count of §1, and
  `a_pass_costs_the_rect_around_its_edges_or_its_target` (`src/replay/edge_rects.rs`) its price, and
  `the_fills_of_each_layer_are_priced_by_a_pass_of_its_own` the sum over targets.
- `triangles_there_is_no_memory_for_leave_the_frame_its_tiles` holds the refusal of §2, and
  `bytes_no_frame_uploads_are_held_only_while_their_path_is` (`src/record/path_tiles/pages.rs`) what
  waits for the sheets.
- `a_kept_recording_in_a_layer_is_settled_in_every_frame` holds §2 for a layer's fills and a recording
  kept over five frames.
- `a_partial_frame_draws_its_fills_as_the_image_was_drawn` redraws a part of a window's retained image
  on either route and compares every pixel with the image before.
- `a_path_the_tiles_refuse_is_drawn_from_triangles` and
  `a_path_no_tile_can_hold_is_refused` hold §3.

## Pros and cons of the options

### 1. A bound for each fill

- Good, because the route is known when a fill is recorded, and only one form of it is ever cut.
- Bad, because of the two errors of the table's reading above: no bound of one fill sees how many
  there are, or whether the frame has a four-sample pass.

### 2. The sum of the frame

- Good and bad as the consequences say.

### 3. The sum kept while recording

- Good, because nothing recorded is changed afterwards.
- Bad, because a frame past the bound pays for the tiles up to it and for the pass, the dearest of
  all outcomes; and which fills are tiles depends on the order they are drawn in.

### 4. The frame before

- Good, because the route is known while recording, and a measured time would fit each GPU.
- Bad, because the first frame of a scene is drawn by the rule of another; the image depends on the
  history, and with a measured time on the load of the machine; and a kept recording holds the route
  of the frame it was made in.

### 5. Smaller tiles for a crowded fill

- Good, because it lowers the cost itself, and with it moves the bound.
- Bad, because a tile lists the pieces in its reach, half a unit past its sides, so halving a tile
  halves its lists only while the reach is small beside it, and has four times the vertices. It moves
  the point where the routes cross and leaves the question. It can be added under this rule.

## More information

The measurements are of one run on each adapter, on Windows; Vulkan gave the same order of scenes with
the pass at 1.0 ms. The triangles of the table are those of a whole frame of `lyon` meshes in a pass over
the target, each kept as ADR-0466 keeps one, and not the triangles of §2, whose time is still owed
([gaps](../gaps.md)). The bench is not in the repository. The mask atlas of ADR-0512, option 9, would
draw the crowded fills of a frame at one sample for a texel a pixel, and would then be weighed in
place of the triangles.
