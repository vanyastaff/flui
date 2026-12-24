# ADR-0515: The fills of a frame are tiles while their pieces cost less than a four-sample pass

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
  §4 only (that a fill of more than eight pieces to a tile of its box is refused, and that a fill
  the tiles take is drawn as tiles whatever else its frame draws)
- **Related:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (the pass the other route draws in),
  [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (the mesh a fill is drawn from then),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the recordings kept between frames)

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
   target costs, once the frame is recorded; past it all its fills are drawn from triangles.
3. The same sum kept while recording: fills are tiles until it passes the bound.
4. The sum, or the measured GPU time, of the frame before.
5. Smaller tiles for a crowded fill, so that a pixel adds up fewer pieces.

## Decision

Chosen option: 2. The cost of the tiles is a sum over the frame, and the cost they save is one pass
for the frame, so the two are compared where both are known.

### §1 The bound is a piece for each twenty pixels of the target

On the UHD 770 a listed piece takes 10 to 15 nanoseconds in every scene measured, whatever the shape,
its size and its turn, and a four-sample pass over 1920 by 1080 pixels with its resolve takes 1.35 ms
in Direct3D 12 and 1.0 ms in Vulkan: 108 and 87 thousand pieces. The bound is one piece for each
twenty pixels of the target, 103,680 pieces there, and 4096 for a target too small to be let as many
(`PIXELS_A_PIECE` and `PIECES_AT_LEAST`, `record/batches/frame_fills.rs`).

The sum is of the pieces of each fill's tiles, once for each copy drawn, a copy counted by the part of
its box its scissor leaves (`DrawSegment::copies_in_sight`).

### §2 The frame is settled between its record and its joins

`DrawBatcher::draw_path` records each fill the tiles take as tiles. `DrawBatcher::settle_fills` runs
in `FramePainter::render_with_load` when the frame is recorded whole, over every segment, those of
layers, filters and 3D surfaces included, and before the runs are joined. Under the bound it changes
nothing. Past it, it makes each run of tiles a run of meshes: the mesh is cut from the path the tiles'
entry keeps, is an entry of the path cache as any fill's (ADR-0466), and is placed by the instance's
transform taken back from tile space to the path's own (`TileMesh::placed`). The image is the one the
frame has when its fills are recorded as meshes.

A kept recording was taken before that step, so it holds tiles, and each frame it is spliced into
decides for itself. A run whose mesh cannot be had, for a full cache or a path `lyon` fails on, stays
tiles.

A partial frame records only what its damage reaches, so its sum says nothing of the scene, and its
fills lie beside pixels it leaves alone. It draws them by the route of the image it redraws a part of
(`FillRoute`): `RetainedTarget::commit` keeps the route with the image, and `FrameProtocol::run` hands
it to the painter (`FramePainter::follow_fills`). A scene that passes the bound in partial frames
changes its route with the next frame that draws the whole image.

### §3 A fill is refused only for what a sheet cannot hold

The rule of eight pieces a tile goes. The tiles refuse a fill of more than 262,144 pieces, the
capacity of the largest sheet, and cutting stops there.

### Consequences

- Good, because a frame has a four-sample pass for its fills or their tiles, not both: the icons of
  16 px take 1214 microseconds on the UHD 770 in place of 2359.
- Good, because letters in the hundreds and thousands, and any scene whose tiles list more than the
  bound, cost no more than they did from triangles.
- Good, because the route is a function of the content and size of the frame that drew the image whole.
- Bad, because on a fast GPU, whose tiles stay ahead for longer, a frame past the bound is drawn the
  slower way: 0.13 to 0.27 ms more on the RTX 3070 Ti in the scenes of letters. The adapter that
  decides loses 1 to 3 ms by the other choice.
- Bad, because a scene that grows past the bound changes the edges of all its fills between two
  frames, from 256 levels to five, and back as it shrinks. A margin that keeps a scene on its route
  would make the image depend on the frames before.
- Bad, because a frame past the bound has cut and uploaded the tiles it does not draw, once for each
  shape, and holds a mesh beside them.
- Bad, because a frame with a stroke or another draw at four samples has that pass anyway, and its
  tiles are weighed as if they saved it. Taking that into account would change the edges of every
  icon while a stroke is on screen.
- Neutral, because a fill of a few pixels with many edges is tiles in a small frame, exact at a cost
  below that of a pass.

### Confirmation

- `a_frame_draws_its_fills_one_way` (`src/tests/frame_fills_readback.rs`) draws a frame under the
  bound, with no four-sample pass, and one past it, whose image is compared with the same fills
  recorded as meshes, under a turn and an uneven scale, a fill of three pieces among them; the frame
  after is tiles again, bit for bit.
- `a_fill_the_scissor_hides_does_not_count` holds the count of §1.
- `a_kept_recording_in_a_layer_is_settled_in_every_frame` holds §2 for a layer's fills and a recording
  kept over five frames, with the mesh on the GPU and without.
- `a_partial_frame_draws_its_fills_as_the_image_was_drawn` redraws a part of a window's retained image
  on either route and compares every pixel with the image before.
- `a_stroke_and_a_fill_past_a_sheet_are_drawn_from_triangles` and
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
the pass at 1.0 ms. The bench is not in the repository. The mask atlas of ADR-0512, option 9, would
draw the crowded fills of a frame at one sample for a texel a pixel, and would then be weighed in
place of the triangles.
