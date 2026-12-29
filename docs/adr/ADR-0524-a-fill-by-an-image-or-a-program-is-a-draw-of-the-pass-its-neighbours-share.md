# ADR-0524: A fill by an image or a program is a draw of the pass its neighbours share

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-28: an anti-aliased path is covered by its tiles (ADR-0555), and the triangles are
  what is left; 2026-12-29: the blocks of a draw are counted again (ADR-0564)
- **Supersedes:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §1 only, and only its rule that a shader fill is a composite with a pass of its own
- **Related:** [ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)
  (the slot such a fill reads), [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  (its strokes), [ADR-0510](ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md)
  (the order it joins), [ADR-0467](ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)
  (programs and their uniform), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §4 (the grid its box is fitted to)

## Context and problem statement

`Shader::Image` and `Shader::Fragment` are paints, as a colour and a gradient are, and an application
writes them where it wants a tiled picture, a round avatar or an animated background. In the engine each
such fill was an item of the frame beside the segments of ordinary draws:

- it closed the open segment, opened a render pass, drew one box and ended the pass, so 24 cards tiled
  with an image were 25 passes, and each pass loads and stores the whole target of a tiling GPU;
- under one rounded clip it resolved a coverage mask, a texture and a pass more, where its neighbours
  read the slot they carry;
- it made a bind group for every draw of every frame, since its uniform and its textures shared one;
- under `Src`, `Clear`, `DstIn` and the other modes that keep coverage apart from colour, the corners a
  rounded box leaves out were written as if the box were square, and erased what stood behind them.

What does a fill that has a pipeline of its own need, to be drawn as the others are?

## Decision drivers

- A fill costs a frame its pixels, not a pass, a mask or an object made for it.
- What it draws is what a gradient in its place would: the same edge, clip, blend and order.
- A program an application registers has few pipelines, and a warm-up builds no more for this.

## Considered options

1. A pass for each fill, made cheaper: the mask and the bind group kept, the pass bounded to the box.
2. A run of the segment, whose draws each bind the textures they read and a block of the uniform ring.
3. Instances of one draw that find their image in a table of textures.
4. The fill painted into an atlas once, and drawn from there as a picture.

## Decision

Chosen option: 2.

### §1 The draw

A fill is a `ShaderFill` in an arena of its segment (`record/command_ir/shader_fills.rs`), named by a
`DrawRun::ShaderFill`, so the order of runs, the joining of runs, a kept recording and its splice hold for
it as for the rest. What it covers is a rounded box, the tiles of a path (ADR-0555) or a range of the
segment's meshes.

Two bind groups part what changes from what does not. The textures and samplers are group 1, made once
and kept while the images stand (`ImageBindings`); a program's group is admitted as two prepared objects,
since it binds six resources and the device has room for four an object. What is the one draw's own, its
box, transform, clip slot and the uniforms of its program, is a block of the uniform ring at group 2, bound
at an offset. So a frame that repeats creates nothing.

### §2 The pass

`ShaderFill::pass` answers which pass a fill is drawn in, and a run holds fills of one answer:

| `FillPass` | Fill | Pass |
|---|---|---|
| `Shared` | one that blends in place: an absorbing mode, or any fixed mode over whole pixels | the pass of one sample its neighbours are drawn in |
| `Stepped` | a stroke whose triangles overlap (ADR-0481) | one with a depth attachment, beside other such strokes |
| `Own` | one whose blend keeps its coverage apart or reads the target, and a program that masks a layer | passes of its own, over the pixels it covers |

A fill is never drawn at four samples: its shader computes the coverage of a box and of a path's tiles, and a twin
pipeline would double what an application waits for. So a pass that is at four samples for the edges of
its neighbours ends before a fill and opens again after it. Nor is a fill drawn in the early-Z pass; a
segment that holds one is drawn in paint order.

A pipeline a pass cannot find while it is open would lose the draw, so every pipeline of a segment's
fills is asked for before its first pass opens, and a program the device refuses fails there: the frame
for a fill, the masked content for a mask (ADR-0467 §3).

### §3 The clip and the box

A fill reads its slot in every pass, one that keeps its coverage apart too: the slot is folded into the
coverage it writes. It takes a mask only in a run of the form `Mask` (ADR-0489).

A box is fitted to the device grid, a program's as an image's. A program's `uv` spans the box as it was
recorded, which its uniform holds beside the fitted one (`uv_box`), so a card that snaps to a pixel does
not move what its program draws.

A box with square corners on the device grid, under no clip but a scissor, covers each of its pixels
whole, so `Src` or `Plus` over it is drawn in place, scissored to those pixels. `ShaderFill::under` answers
this from the fill as it stands and the form of the chain over it. A kept recording is entered under
whatever clip its layer has in the frame, so the splice asks again, and parts or joins the runs of fills by
what it is told (`DrawSegment::record_fills`).

### Consequences

- Good, because a page of cards filled by an image or a program is one pass, with no mask under a rounded
  clip and no object made in a warm frame.
- Good, because the modes that keep coverage apart leave the corners of a box as they stood.
- Bad, because each fill is still a draw, with a block of the ring: 240 bytes for an image, and for a
  program 416 and the uniforms it was given.
- Bad, because the triangles of a path that is not tiles, one that shares its edges or that the tiles refuse,
  have no smoothed edge at one sample ([gaps](../gaps.md#a-path-as-tiles-what-is-left)).
- Bad, because a program's edges in a stretch of paths in triangles part that stretch's four-sample pass.

### Confirmation

- `src/tests/shader_fill_readback.rs`: `fills_between_boxes_share_a_pass_read_the_clip_in_place_and_keep_their_groups`
  counts the passes, masks and groups; `fills_drawn_at_random_look_as_gradients_do` draws random frames of
  boxes, fills, clips and modes twice, the second time with gradients of the same colour, and compares the
  pixels; `a_fill_is_cut_by_a_slot_as_by_a_mask` and `a_programs_box_is_fitted_to_the_grid_and_its_uv_is_not`
  hold §3; `a_shaders_stroke_covers_once_between_two_fills` and
  `a_program_masks_a_layer_as_a_gradient_does_without_a_copy` hold §2's other two rows, and
  `a_program_reads_zero_past_its_own_uniforms` the block of §1.
- `a_recording_spliced_after_another_prefix_equals_one_recorded_there` (`src/tests/version_readback/recordings.rs`)
  splices recordings that hold fills, one of them into a rounded clip and out of one, and
  `a_frame_admits_what_its_draws_bind`
  (`src/tests/memory_ledger.rs`) holds what their groups are admitted as.
- The warm-up tests (`src/gpu_context/warm_up_tests.rs`) draw each kind of fill and build no pipeline in a
  warmed frame.

## Pros and cons of the options

### 1. A cheaper pass for each fill

- Good, because recording and replay keep their shapes.
- Bad, because the pass is the cost: on a tiling GPU it stores and loads what it does not draw, and a pass
  bounded to a box still ends the one its neighbours share.

### 2. A run of the segment

- Good, because order, joining, clips, splicing and capture are solved once, for every kind of draw.
- Bad, because a draw binds its own block, so 200 fills are 200 draws.

### 3. Instances that find their image in a table

- Good, because fills of different images are one draw.
- Bad, because it needs binding arrays indexed per instance, which WebGPU, WebGL2 and many mobile drivers
  do not have, so the engine would hold both shapes; and a program is a pipeline of its own in any case.

### 4. Painted once into an atlas

- Good, because a fill that stands still becomes a sprite.
- Bad, because a program is usually animated and a tiled fill usually large: each change paints it anew in
  a pass, and it is drawn a second time from the atlas.
