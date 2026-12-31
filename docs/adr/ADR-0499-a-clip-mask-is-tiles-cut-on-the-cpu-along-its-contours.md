# ADR-0499: A clip mask is tiles cut on the CPU along its contours

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-31: the masks of one pass lie side by side in one texture, which one pass draws, where
  each took a texture and a pass (§3, §6)
- **Supersedes:** [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) for how its §3
  lattice is evaluated and for the limits that evaluation set, not for the lattice itself
- **Supersedes:** [ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)
  for two rules only: a shape no mask held took its slot however far from the shape that is, and a
  draw under a mask carried its slot too
- **Related:**
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (the pipelines built ahead of the frames),
  [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (`record` below `replay`)
- **Sources:** `google/skia` branch `chrome/m153`, `linebender/vello@bf5b0f968356bec23fefe76e715e2f91502893eb`

## Context and problem statement

What neither a scissor nor a slot cuts (a draw at the edges of two rounded clips, a free-form path,
two turned rectangles that both cut a draw, anything cut out) is cut by a coverage mask: an
`R8Unorm` texture whose pixels hold how many of 64 samples every link lets through (ADR-0102 §3).
A fragment shader asked the links for that, one pixel at a time, from a uniform of 64 links and 512
edges:

| What it cost | Measured |
|---|---|
| The pipeline that reads paths, on Direct3D 12 (RTX 3070 Ti) | 4.3 s to build; a frame that clips to a path before the warm-up has reached it waits |
| 12 stars of 10 edges in 100 by 100 pixels (UHD 770) | 10.2 ms of GPU time a frame |
| A star of 40 edges over 780 by 500 pixels | the frame is refused: admission counts 64 samples of every edge for every pixel |
| A card growing from under a thousandth of its size under two rounded clips | the frame is refused: the shape or the way into it passes 2^20 in its own space |

The shader is slow where a mask has the least to say: a mask is one value over all of its area
but a line. Who works out the samples of a clip mask, and over which pixels?

## Decision drivers

- The work follows the length of the contours, not the area under them, nor area times edges.
- One lattice for all links: a clip repeated is the clip (ADR-0102 §3), and a hard link asks the
  pixel's centre.
- No first-use wait: a pipeline that is quick to build on every backend.
- No size an application may draw is refused for the way it is stored.
- The portable baseline: no compute, no storage buffer in a fragment stage, a 16 KiB uniform.
- The memory a mask is worked out in is kept from frame to frame, and what one path can ask for is
  bounded before it is taken.

## Considered options

1. The membership shader, as it stands.
2. Tiles found on the CPU, whose pixels a shader tests against the edges of their tile.
3. The contours tessellated into a multisampled target, or a stencil.
4. The area each link leaves of a pixel, worked out exactly and multiplied.
5. The whole mask worked out on the CPU and uploaded, in an atlas.
6. Tiles found on the CPU with the coverage of their pixels in them, which the GPU draws.

## Decision

Chosen option: 6. The samples of a tile of 4 by 4 pixels are 32 rows of 32, which is 32 words: an
edge takes one division for the tile and an addition for a row, and four pixels are counted at
once, so the CPU answers a tile in the time it would take to hand its edges over.

§1. **A chain is contours in the pixels of its mask.** `record::clip_contour::ClipContours` lays
every link out as closed contours of straight edges in `f64`: a rectangle has four, and a curve as
many as keep it within 1/128 of a pixel, a sixteenth of the way between two samples. A curve
beside the mask is its chord. Nothing downstream knows a kind of shape, and no coordinate is
packed: a point has to be a number below 1e150, so that the products of two are finite.

§2. **A cell is halved until its links are decided.** `replay::clip_mask::tiles::MaskTiles`
starts from the whole mask with every edge. A cell whose samples no contour of a link parts is in
or out of that link: out of one, it is dropped; in all, it is one tile, covered whole. Any other
is halved down to 4 by 4 pixels, and each half is handed the edges that pass near it. An edge to
the right of a cell counts for a ray whatever its slope, so a run of them is folded into the two
heights it starts and ends at.

§3. **A tile carries its coverage.** `MaskTile` is the rectangle and 16 bytes, one a pixel. The
pipeline has no bind group: its vertex stage places a corner, and its fragment stage reads the
byte of its pixel. A pixel under no tile is zero from the clear.

The masks that the runs of one pass ask for and no earlier draw left are cut first and drawn together
(`replay::clip_mask::sheet::MaskSheets`): one pass and one draw fill one texture, in which they lie side by
side from multiples of 4 texels on. They take a second texture where they are more than one holds, or of
shapes so unlike that more than half of it would lie empty (`record::sheet_layout`). A draw reads its mask by
its place and its size, which its uniform tells, and reads zero outside of it. A clip that leaves no pixel of
its draws takes no texture.

§4. **The masks of a frame share an allowance of work.** `GpuResources::clip_work_left` starts a
frame at 2^26 units. An edge looked at beside a cell is one, an edge laid out 16, and an edge in a
tile on a contour 32, near enough the time each takes: the whole allowance is 0.15 to 0.35 s of the
core below, and 128 MiB of edges laid out. Every mask is charged, those of a group's composite and
of a 3D scene included. The mask that would pass what is left is refused with a typed error on the
way: its curves as they are laid out, before the memory for them is asked for, and its tiles as they
are cut. A cell keeps the edges near it while its halves are worked out, so a tile thousands of
curves pass is held once for every halving on the way to it: at most 2^22 edges are held at once,
another 128 MiB, whatever work is left (`HELD_EDGES`). A refusal gives the memory of both back. A
path clip holds up to 65 536 commands (`MAX_PATH_COMMANDS`) and a chain 64 links. 8000 circles 12
pixels across in one path take 0.86 of the allowance.

§5. **A draw carries a slot only where the slot is its clip.** A draw that a masked chain holds
whole reads no mask. `GpuStateStack::active_clip` gives no slot under a chain of the form
`ClipForm::Mask`, so no shape a slot holds only nearly cuts it.

§6. **A mask is kept, and found by its contours.** `replay::clip_mask::kept::KeptMasks` keeps the
textures the last draws cut, and for each mask in them the contours it was cut along. A chain's contours are laid
out as before, and where a kept mask of the same size was cut along the same edges, it is read as it
is: no tile, no upload, no pass. The contours are in the pixels of the mask, and the points they are
made of lie on a grid of 2^-20 of a pixel, which takes what an `f64` rounds off at one place of the
screen and not at another. So this finds the mask of a clip that stands still, of one that moved by
whole pixels and of its copy elsewhere in the frame. A mask is read by later frames once its own was
submitted, and within its frame only by the replay that drew it. One that more than eight draws in a
row did not use is forgotten at the end of the ninth, after all its windows (ADR-0461 §2). A texture of
which less than half is kept then goes back to the layer pool, and a mask still in use there is drawn once
more, in a smaller one. The memory ledger counts the textures as a cache and, over its budget or under
pressure, drops them in its order (ADR-0461 §3), and their contours hold 2^19 edges, 16 MiB, at most:
a mask past them is drawn and not kept.

### Consequences

- Good, because the cost follows the contours. On one core of a 2.1 GHz Xeon a star of 10 edges in
  100 by 100 pixels takes 19 µs, one of 40 edges over 780 by 500 pixels 0.33 ms, a card of 340 by
  120 with round corners 40 µs, a circle 1000 across 0.42 ms, a rectangle of 1800 by 900 turned by
  an angle 0.23 ms, and 4000 circles 12 pixels across in one path 65 ms. The masks of 12 cards, each
  under three nested clips, take 99 888 units, where admission counted 21 993 984 samples.
- Good, because the tape of links, its packing, its limits in `f32` and the two-box interior are gone.
- Good, because a mask needs no uniform buffer, so a device with two of them a stage draws every
  clip.
- Good, because a clip that rests, scrolls by whole pixels or repeats costs its contours alone.
- Bad, because a frame spends CPU time on a mask where it spent the GPU's, on the thread that
  encodes it. §6 leaves that to a clip that changes, turns or moves by a part of a pixel. Many large
  free-form clips can take a frame's whole budget: §4 bounds them at some frames' time, not at a
  part of one, and no perf scenario holds the milliseconds above.
- Bad, because a mask that rests holds its texture between frames, which went to the 16 idle ones
  of the layer pool before.

### Confirmation

- `a_pixel_of_a_mask_holds_the_share_of_its_samples_that_pass` and
  `a_sample_on_an_edge_counts_for_one_side_of_it` compare every pixel of 400 random chains with
  their definition, each sample asked of each link;
  `a_mask_read_back_holds_the_coverage_of_its_tiles` reads the drawn mask back.
- `the_work_of_a_mask_follows_its_contours` holds §2's growth, an edge beside a cell looked at once,
  and §4's refusal at both steps; `a_path_clip_past_the_work_of_a_frame_is_refused_and_the_next_draws`
  holds the refusal of a frame, what it gives back and the frame after it, and
  `a_mask_holds_a_bounded_number_of_edges` §4's bound on the edges held.
- `a_curve_cuts_a_mask_as_its_points_do` holds the curves of §1, and
  `an_edge_from_far_away_crosses_a_mask_where_it_should` its coordinates.
- `a_path_clip_of_any_size_cuts_its_frame` and
  `a_path_made_as_a_shape_clips_as_it_at_any_size` draw what was refused.
- `masks_of_one_pass_share_a_texture`, `a_clip_that_stands_twice_in_a_pass_is_one_mask` and
  `a_texture_is_not_held_for_one_small_mask_in_it` hold the shared texture of §3 and §6.
- `a_chain_is_cut_by_what_its_draws_carry` holds §5.
- `a_clip_that_moves_by_whole_pixels_keeps_its_mask` holds what §6 finds,
  `a_mask_is_found_by_its_contours_and_not_by_their_hash` that nothing else is found,
  `a_mask_of_a_lost_frame_is_not_read` and `a_replay_does_not_read_what_another_of_its_frame_drew`
  who may read, `a_mask_no_draw_uses_goes_back_to_the_pool` and
  `the_ledger_counts_a_kept_mask_and_takes_it_back` and
  `the_budget_takes_the_mask_used_longest_ago` the memory.

## Pros and cons of the options

### Option 1: the membership shader

- Good, because it needs no CPU time beyond the packing of a chain.
- Bad, by every row of the table above.

### Option 2: tiles whose edges a shader tests

- Good, because the CPU stops at the lists of edges.
- Bad, because the lists need a texture or a uniform page where a fragment stage reads no storage
  buffer, the shader keeps the loop over links and edges that takes the seconds to build, and the
  lists of a tile are longer than its 16 bytes of coverage.

### Option 3: multisampling or a stencil

- Good, because the hardware finds the edges.
- Bad, because WebGPU promises 4 samples where the lattice has 64, a chain takes a pass a link,
  and a stencil of many links needs a bit for each.

### Option 4: exact area

- Good, because one link is exact and cheap: Vello's sparse strips
  (`sparse_strips/vello_hybrid`) hand the GPU strips of such areas.
- Bad, because areas multiply: a clip under itself thins its edge, which ADR-0102 §3 refuses.
  Skia's Graphite took the same turn for paths: its sparse strips count samples in the tiles of a
  contour on the CPU, by a table where this counts by rows
  (`src/gpu/graphite/sparse_strips/StripProcessorScalar.h`).

### Option 5: the whole mask on the CPU

- Good, because a mask that stands still is uploaded once: Graphite's `ClipAtlasManager` keeps
  masks in an atlas of 2048 by 2048 by the key of their clip.
- Bad, because a clip over a window is filled and uploaded by the byte, 8 MB at 4K, for the few
  thousand pixels an edge crosses, and one that moves pays that each frame.
