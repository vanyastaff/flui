# ADR-0482: A four-sample pass is bounded to the rects that hold its edges where they cost less than its target

- **Status:** Implemented (2026-12-21)
- **Date:** 2026-12-21
- **Supersedes:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  for the area a `Four` pass covers only: its rejection of option 10, and §3's rule that the
  attachment of a pass with a tessellated edge has the size of its target (of its damage rect in a
  partial frame); and, for a rect, its rule that a refused scratch refuses the frame: it is a downgrade
- **Related:** [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  (the rect-sized pass, `PartialFourSample`, this record reuses),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger that admits each attachment and scratch),
  [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (a resident mesh, which now keeps the box of its positions),
  [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  (the stroke depth a rect's pass carries),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the region planner, priced the same way)

## Context and problem statement

ADR-0454 draws a pass that holds a tessellated edge at four samples over its whole target. One
16x16 icon then costs a full frame a 4x attachment of the window and its resolve. ADR-0454 could not
show its own bar for that frame on an Intel UHD Graphics 770: up to 1.4 ms at 1920x1080 and 4.5 ms
at 3840x2160. Over what area does a pass with a tessellated edge draw at four samples?

## Decision drivers

- An icon costs a frame by its own size, not by the window's.
- The pixels stay those of ADR-0454: every tessellated edge at four samples, in every blend mode,
  under every clip, in draw order.
- No device gets slower: a pass over a large target is cheap on a GPU with memory of its own, and
  its four samples cost no bandwidth where they stay in tile memory.
- The CPU rasterises nothing, and a moving path costs what a still one does.

## Considered options

1. The whole target, as ADR-0454 decides.
2. The bounding box of the pass's edges.
3. Up to four rects that hold the edges, or the whole target, whichever is predicted cheaper.
4. An atlas of small paths, rasterised on the CPU to A8, or on the GPU at four samples, and drawn
   as textured quads.

## Decision

Chosen option: 3. It keeps ADR-0454's pixels, is the only option that makes both an icon and two
icons in opposite corners cheap, and gives way to option 1 where that is faster.

**The rects.** `EdgeRects::plan` (`replay/edge_rects.rs`) walks the tessellated runs of a pass and
adds the box of each triangle, resident mesh instance and gradient mesh quad, cut by its scissor,
to one of at most `EdgeRects::MAX` (4) rects: the one whose area it grows least, or a new one while
that is cheaper. It stops as soon as the rects cost more than the whole target, so a page of paths
pays for a part of the walk. Two rects that cost no less apart are joined.

**The pass.** The runs of the pass draw once at one sample over the target, without their
tessellated edges, and once more at four samples over each rect, in a `PartialFourSample` (an
attachment of the rect rounded up to 64 px, resolved into a pool scratch whose rect is copied into
the target). Every rect is seeded from the target before the one-sample pass, or cleared when the
pass clears, so a rect blends its runs once, over what the target held before them. A rect whose
attachment or scratch the ledger refuses counts a downgrade, and the one-sample pass then draws the
tessellated runs too, aliased, as ADR-0454's downgrade does. A pass whose edges are all cut away
opens no four-sample pass.

**The price.** `RectCost` states a rect in pixels of a whole-target four-sample pass:
`pass + texel * attachment texels`, against the area of the target (of the damage rect in a partial
frame).

| Adapter | `pass` | `texel` |
|---|---|---|
| `DeviceType::DiscreteGpu` | 3 000 000 | 4 |
| every other type | 100 000 | 2 |

**The whole target stays** unless `AdapterInfo::transient_saves_memory` is `Some(false)`
(`EdgeShape::on`): where the four samples live in tile memory a second pass costs a load and a
store of the target, and WebGPU and GLES do not say. It also stays for:

- a target the rects cannot be copied into or seeded from, and a format without four samples;
- an edge whose box is not known (a non-finite vertex, a resident mesh the cache no longer holds);
- a pass of more than 8192 triangles drawn from CPU vertices (`EdgeRects::MAX_TRIANGLES`), whose walk
  may cost more than it saves; a resident mesh is one box, however large;
- a run whose blend replay draws in a pass of its own (`replay/flush/coverage.rs`).

### Consequences

- Good, because a full frame with one 16x16 icon takes 4.2 ms instead of 7.7 ms at 3840x2160 and
  2.5 ms instead of 4.1 ms at 1920x1080 on a UHD Graphics 770, and 0.52 ms instead of 0.62 ms at
  3840x2160 on an RTX 3070 Ti (CPU plus GPU).
- Good, because a four-sample attachment has the size of its edges: 64 x 64 texels for that icon,
  65 536 B in `Rgba8Unorm`, instead of 132 710 400 B at 3840x2160.
- Bad, because the pass's runs are encoded once for the target and once for each rect, 20 to 25 us
  of CPU time a rect in the bench below.
- Bad, because a clipped pass resolves its clip masks once for the target and once for each rect.
- Bad, because an attachment and its scratches are found by their exact size: a path whose box grows
  creates them again at each 64 px step, where a whole-target attachment is created once.
- Bad, because a browser and a GLES device keep the whole target, an integrated desktop GPU there
  included.
- Bad, because the weights are fitted on two GPUs, and an adapter's type stands for its bandwidth.
- Neutral, because a rotated image quad takes the sample mask's coverage at its edge only where it
  crosses a rect; outside, it is drawn as in a pass without a path.
- Neutral, because a gradient's dither pattern starts at a rect's corner inside it, within 1/255.
- Neutral, because a rect places its vertices from its own corner, where `f32` rounds them apart from
  the whole target's: a vertex at the boundary of two subpixel steps may take the other one, which
  can move a sample. On lavapipe one edge pixel of 43 464 differed, by 13/255, over a triangle and
  circles of 300, 2 000 and 10 000 corners drawn in 60 places each. It was on the last circle, whose
  corners are 0.025 px apart.

### Confirmation

- `edge_rects_give_the_pixels_of_a_whole_target_pass`,
  `edge_rects_of_a_loaded_root_keep_what_it_held`,
  `paths_all_over_a_page_take_at_most_the_rects_a_pass_may_have` and
  `a_partial_frame_bounds_its_samples_to_the_edges_in_its_damage`
  (`crates/flui-engine/src/tests/edge_rects_readback.rs`) hold the pixels to a whole-target pass
  within 1/255, for each kind of tessellated run, clips, blend modes, a loading pass, a group's own
  target and a partial frame, and the resolved bytes below it.
- `a_refused_rect_draws_its_edges_at_one_sample`, `a_refused_scratch_draws_its_edges_at_one_sample`,
  `a_dense_path_is_bounded_once_its_mesh_is_resident` and
  `edges_outside_the_target_open_no_four_sample_pass`, in the same module, hold the exits.
- `a_pass_takes_the_shape_measured_faster`, `rects_that_grow_together_are_joined`,
  `a_scissor_is_cut_in_the_targets_own_texels`, `a_tile_memory_adapter_keeps_the_whole_target` and
  `a_non_finite_edge_bounds_no_rect` (`crates/flui-engine/src/replay/edge_rects.rs`) hold the rects
  and their price.
- `crates/flui-engine/benches/edge_rects.rs` compares the two shapes and the engine's choice.
  Measured on 2026-12-21 on Windows 11 under Direct3D 12, a full frame that clears, 400 rects under
  the icons, medians of 40 interleaved rounds, CPU plus GPU time in microseconds:

  | Icons | Window | UHD 770: whole, rects, choice | RTX 3070 Ti: whole, rects, choice |
  |---|---|---|---|
  | one, 16 px | 1280x720 | 2009, 1350, 1333 | 426, 438, 408 |
  | one, 16 px | 1920x1080 | 4123, 2523, 2465 | 283, 283, 285 |
  | one, 16 px | 3840x2160 | 7726, 4158, 4154 | 615, 516, 519 |
  | one, 600 px | 3840x2160 | 7784, 4434, 4451 | 592, 514, 512 |
  | four corners, 24 px | 1920x1080 | 3418, 2207, 2182 | 285, 334, 286 |
  | four corners, 24 px | 3840x2160 | 7591, 4296, 4237 | 702, 715, 715 |
  | 20 in a column, 24 px | 3840x2160 | 7706, 4297, 4258 | 663, 631, 565 |
  | 5 x 5 over the page, 24 px | 3840x2160 | 7553, 6293, 6258 | 748, 1030, 753 |

  The choice is within 2 % of the faster shape in all 27 rows the bench prints on the UHD 770 and in
  25 on the RTX 3070 Ti, whose clock moves between rounds: in the other two (16 % and 25 %) the
  choice encoded the same passes as the faster shape.
- ADR-0454's bar for its sparse frame (`path_scene` of
  `crates/flui-engine/benches/render_throughput.rs`, which loads its target): one 16x16 icon may
  cost 0.25 ms at 1920x1080 and 1 ms at 3840x2160. On the UHD Graphics 770 the frame takes 0.88 ms
  with the icon and 0.63 ms without it at 1920x1080, and 0.90 ms and 0.80 ms at 3840x2160 (Criterion,
  20 samples, medians); on the RTX 3070 Ti it takes 0.30 ms and 0.19 ms at 3840x2160.

## Pros and cons of the options

### 1. The whole target

- Good, because a pass encodes its runs once.
- Bad, because one icon costs four samples of every pixel of the window, 1.3 to 4 ms on an
  integrated GPU.

### 2. The bounding box of the pass's edges

- Good, because it needs no clustering.
- Bad, because two icons in opposite corners, the usual toolbar and floating button, take the whole
  window back.

### 3. Up to four rects, or the whole target

- Good, because it draws the whole target's pixels, but for the rounding of a vertex, with no new
  pipeline and no new resource: the partial frame's rect pass serves it.
- Bad, because it carries a price that has to be measured.

### 4. An atlas of small paths

- Good, because a path drawn unchanged in many frames costs one textured quad, in a one-sample pass.
- Bad, because an entry holds one scale, rotation and subpixel phase of a path: an animated icon is
  rasterised again each frame, on the CPU or in a pass of its own.
- Bad, because it holds memory between frames, with an eviction rule, and covers small paths only:
  a chart or a stroke across a card still needs option 1 or 3.
- Bad, because a mode that replaces what it covers needs its coverage as a second blend source,
  which WebGL2 and some Vulkan devices lack.

## More information

- Skia Graphite draws paths from a CPU-rasterised atlas on GPUs without tile memory
  ([*Introducing Skia Graphite*](https://blog.google/chromium/introducing-skia-graphite-chromes/),
  2025-07-08). An atlas can be added above this decision; frames full of small still icons on an
  integrated GPU, which take the whole target here, would be the reason to.
- Not measured: an Apple, Mali or Adreno GPU, Vulkan and Metal, and a discrete GPU other than the
  RTX 3070 Ti. The row "A 2D pass that draws a tessellated edge draws at four samples" of
  [Displays and metrics](../platform-parity.md#displays-and-metrics) owes the device runs.
