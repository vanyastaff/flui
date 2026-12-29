# ADR-0506: A blur halves its input to a sigma of 1.5 to 3.3 texels, and one route draws every sigma

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Related:**
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (every pass of a blur writes a target the frame graph binds),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) §6 (the bound on a blur's
  reach that the paint walk keeps),
  [ADR-0468](ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md)
  (a backdrop's chain is planned backwards from its output)
- **Revised:** 2026-12-24: "Failure paths" draws a sigma past the greatest a pass draws as that greatest and names
  no other refusal, since a filter's lengths are finite and not negative by their type (ADR-0447 §8). The greatest
  sigma is 540 and was 1600, and a layer's blurs that read more than a texture holds are cut around the viewport (§3);
  2026-12-26: a kernel no device axis holds takes the passes of an oblique line (ADR-0447 §5), and §3 and §4 count them
- **Sources:** `google/skia@a6d4367a961e`, `flutter/flutter@5aa48fd726ce` (`engine/src/flutter/impeller`),
  `linebender/vello@b14c41d4efb5`; Bjørge, "Bandwidth-Efficient Rendering" (SIGGRAPH 2015); Nehab, Maximo, Lima
  and Hoppe, "GPU-Efficient Recursive Filtering and Summed-Area Tables" (SIGGRAPH Asia 2011); Sigg and Hadwiger,
  "Fast Third-Order Texture Filtering" (GPU Gems 2, 2005)

## Context and problem statement

Before this record `flui-engine` drew a blur by one of three routes, which `flui-painting` chose
between for the engine and the damage closure:

| Sigma in device pixels | Route | Texture fetches a pixel | Largest error of a step, codes of 255 |
|---|---|---|---|
| up to 12, or a `Repeat` or `Mirror` edge, or axes more than 1.5 apart up to about 11.8 | two Gaussian passes at full size, radius up to 36 | 14 at sigma 1.5, 22 at 3, 34 at 5, 66 at 10 | 0.65 |
| 12 to 66.4 on both axes | a Dual Kawase pyramid of 3 to 5 levels | 12.1 to 12.3 | 1.8 to 3.6 |
| any other | the input halved until the radius is 36 or less, two Gaussian passes, one bilinear enlargement | up to 23 | under 2 |

The common blurs of an interface were the dearest: a material of sigma 10 behind an app bar cost 66 fetches a
pixel, and one of sigma 30 cost 12. Three rules had to agree, the pyramid's variance was two coefficients fitted
to what it drew, and the shape it drew was the farthest from a Gaussian of all. Which one route draws every sigma,
at a bounded cost and within a code of 255 of the Gaussian?

The errors are of a step from 0 to 255 against the integral of the Gaussian, at the worst phase of the step
against the reduced texels, computed in `f64`; a pass's rounding to eight bits is apart from them.

## Decision drivers

- Fetches a pixel, which a blur's GPU time follows on an integrated GPU and a phone.
- The picture: a blur within one code of the Gaussian it names, and content that moves under it, or a panel
  that moves over content, changes no pixel by a code for the reduced grid's sake (flutter/flutter#140193 is that
  shimmer).
- An animated sigma crosses no change of route a person can see.
- One rule for the engine, the paint walk's reach and the damage closure.
- A panel that shows a strip of a blur pays for the strip.
- WebGL2 and OpenGL ES 3.0, which have no compute stage and no storage texture.

## Considered options

1. Keep the three routes.
2. Halve per axis to the smallest sigma that stays exact, blur there, and double back a level at a time.
3. Halve as in 2 and enlarge once.
4. A Dual Kawase pyramid at every sigma past 3.
5. A recursive Gaussian in a compute pass.
6. The input's mip chain, read between two levels.

## Decision

Chosen option: 2. It is the scheme Vello's sparse strips renderer draws its filters with, with a higher least
sigma, a kernel whose variance is exact, and passes that write only what the next one reads.

### 1. An axis is halved while 1.5 texels of sigma are left

`flui_painting::paint::BlurAxis::of(sigma)` holds an axis' halvings and the sigma left for the Gaussian:

- One level of the way down and up adds `0.75 + 0.75` texels² of variance in the texels it starts from: the
  halving weighs four texels by `[1 3 3 1] / 8`, and the doubling weighs two by `[3 1] / 4`. So a level leaves
  `(v - 1.5) / 4` texels² of the variance `v` it is given.
- An axis takes a further level while that leaves a sigma of 1.5 texels or more. The first level comes at a sigma
  of 3.24 device pixels, and the sigma left is under 3.24 at every level, so the Gaussian reads at most
  `BlurAxis::MAX_RADIUS` = 10 texels on each side.
- A sigma past `BlurAxis::MAX_SIGMA` = 540 is drawn as that one, as `MAX_MORPHOLOGY_RADIUS` bounds a morphology:
  `MAX_HALVINGS` = 8 levels hold the kernel inside 10 texels up to it. Along the axes it reads 2301 pixels to each side, so what one
  blur reads over a window of 3500 pixels fits a texture of 8192. Skia stops at 532 and Impeller at 500
  (`kMaxSigma` of both). A sigma under a sixteenth of a pixel shows nothing and is no blur.

The axes are independent: a blur of `(100, 10)` halves one five times and the other twice, and the tile mode
chooses nothing. The sigma is rounded to `f32`, the engine's own, before it is weighed, so the damage closure and
the engine count the same halvings at a threshold.

### 2. The kernel is weighed on the CPU and has the variance it is given

`filters::blur::Kernel` solves the sigma whose Gaussian, cut at three of the asked sigma and normalized over
whole texels, has the variance asked for, and pairs neighbouring texels for one bilinear fetch each. The pass takes
its centre weight and five pairs as uniforms, so the shader computes no exponential. It fetches three pairs a side,
and the two outer ones where the kernel is past six texels: two loops of constant bounds, which a compiler
unrolls, behind one uniform branch. A bound taken from a uniform or an instance costs 1.5 to 3 times as much on the
hardware this engine is timed on.

### 3. The passes, planned from the last to the first

For `l` levels, the larger of the two axes', a blur is `l` halvings of four bilinear fetches, the Gaussian across,
the Gaussian down, and `l` doublings of one bilinear fetch: at most `2 · l + 2` passes. An axis that is not blurred
takes no Gaussian pass. A kernel turned or sheared off the axes takes one Gaussian along an axis at most and up to
seven passes along an oblique line after it, eleven fetches each (`flui_painting::paint::BlurKernel`, ADR-0447 §5).
Where a chain ends in the blur, of a backdrop or of a layer, the composite reads the result bilinearly and draws the last
doubling itself (`BlurTerminal::Reduced`): `l - 1` doublings are left, and a result half as long along each halved axis.

`record::blur_plan::BlurPlan` walks the passes backwards from the output, and each writes the texels the next one
reads. `Span` holds them by level and place, counted from the root's origin:

- **A blur costs what it shows** and its reach around that, whatever the size of its input.
- **A level's texel covers the same device pixels in every frame.** A panel that slides over still content, and a
  viewport that cuts a layer elsewhere, read the same texels and draw the same pixels.
- **The first pass alone addresses the tile mode.** It writes what the mode extends the content to, as far as the
  later passes read, and they read their source as it is.
- **Past a `Decal` or `Clamp` content every texel is alike**, so a pass stops a texel or two past the last that
  differs, and the clamped edge stands for the rest. The passes of a wide blur over a small shape stay near the
  shape's size.
- **A pass is as many texels long wherever its output lies.** Which texels it needs depends on where the output falls
  between them, by one more or less at each level; it writes the larger number. A panel that slides draws into
  textures of the sizes the frame before used, which the pool gives back (`texture_pool::MAX_IDLE`), while its reach
  lies inside the attachment: nearer to an edge the edge cuts what it reads, and that changes with each pixel.

A backdrop's blur writes a frame of its own like any other step that moves pixels, cut to what the steps after it
show, up to the next blur. A frame that another blur reads is cut to the device's texture limit around what that blur
draws, which then draws as if the backdrop ended there; any other past the limit is refused (`record::backdrop_plan`).
A layer's blurs share the frame their input is drawn in, up to the next transform step. One longer than a texture is
cut around what the viewport shows of it (`painter::filter_demand`, ADR-0447 §5), and a blur draws as if its content
ended there.

### 4. The reach is the passes' own

`BlurAxis::reach()` is `2^h · r + 3 · (2^h - 1)` device pixels for `h` halvings and a Gaussian of `r` texels: the
kernel's, and 1.5 texels of each level on the way down and up. The engine's planners, `flui-layer`'s damage closure
and the paint walk's bound (ADR-0447 §6) take it. It is at most `5 · sigma + 1`, where the pyramid's was up to 9.8
times its sigma. A kernel with an oblique line reaches `BlurKernel::reach()`, a bound of `8.25 · sigma + 8`.

### Failure paths

- *A pass past the device's texture limit*, which an output near the limit asks for when its extension is as wide as
  the blur's reach, keeps the middle of its texels, and its clamped edge stands for the rest. What a blur reads past the
  limit is cut (§3). An output past the limit is refused before a blur is planned, and so is a frame a transform step
  reads more of than the limit: `RecordError::Limit` for a layer and `Error::PreparedResourceLimit` for a backdrop
  (ADR-0463 §2).
- *A sigma past the greatest a pass draws* is drawn as that greatest (`BlurAxis::MAX_SIGMA`, ADR-0468 §1), and
  `BlurAxis::of` takes one that is not positive as no blur along that axis.

### Consequences

- Good, because a blur costs 5.5 or 7.5 fetches a pixel at sigma 3.3 to 6.6, 3.4 or 3.9 to 13.2 and under 3 past it,
  where it cost 22 to 66 and then 12.
- Good, because the largest error of a step is under 0.6 of a code for every sigma past 2, and moving a step across the
  reduced grid changes a pixel by under 0.9 of a code. Below it whole texels are too few for a Gaussian's shape: a step
  is 2 codes off at a sigma of 1 and 9 at 0.5.
- Good, because one rule holds the picture, the damage and the paint walk's reach: `ImageFilter`'s
  `desired_kawase_levels`, `kawase_tap_offset`, `blur_kernel_sigma`, `blur_kernel_radius`, `blur_downsample_levels`,
  `blur_reduced_sigma` and `blur_renderer_reach`, and `MAX_BLUR_RADIUS`, are gone.
- Good, because the reach no longer steps up where a pyramid takes over.
- Bad, because a blur of sigma 3.3 to 12 runs 4 or 6 render passes where it ran 2, and one of 26 to 66 runs 10 or 12
  where it ran 6 to 10, each one fewer where its chain ends in it (§3). The passes past the first are a quarter of the
  frame and less. A tile-based GPU pays for each pass it loads and stores; no phone has been timed.
- Bad, because each pass rounds to the format of its target: in an 8-bit target a blur of sigma 100 rounds 11 times, and
  12 with a step after it, and a step at sigma 30 was drawn up to 2.5 codes off after 10 roundings.
- Bad, because the passes of one blur share few textures: each level has a size of its own, and the halving to it is
  read while the doubling from it is written. Seven panels of sigma 20 to 60 hold more than sixty. While a sigma
  animates or a panel changes its size the textures change with it, and those of the frame before are held until the
  memory budget or 120 draws end them (ADR-0461).
- Neutral, because a sigma up to 3.24 draws at full size as before, with fewer instructions.
- Bad, because a wide kernel turned off the axes costs up to 55 fetches a pixel where one on them costs 8 (ADR-0447 §5).
- Neutral, because a path's shadow keeps its own rule for the size of its texel (`ShadowTile::plan`): its mask is
  drawn at the reduced size and never halved.

### Confirmation

- `flui-painting`: `tests/blur_kernel.rs` holds §1's bounds over every sigma, that the variances of the levels and the
  Gaussian sum to `sigma²`, and that the reach grows with sigma within `5 · sigma + 1`.
- `flui-engine`, `record::blur_plan`: `a_blur_weighs_its_reach_and_no_more` over every place on the levels' texels,
  `a_blur_costs_what_it_shows` (at most eight fetches a pixel past sigma 3.24 and `2 · l + 2` passes, a strip under a
  sixth of its frame), `a_pass_stops_at_the_first_texel_of_nothing_new`,
  `a_sliding_blurs_passes_keep_their_sizes`, `a_reduced_result_is_read_where_a_doubling_would_read_it` and
  `a_blurs_reach_stays_inside_its_read_closure`; `record::backdrop_plan`:
  `a_blur_before_a_wide_one_stays_within_the_devices_textures`.
- `flui-engine`, `tests::blur_filter`, against a plain `f64` convolution, within 0.6 of a code for the kernel's shape
  and four deviations of what the passes' rounding adds (`drawn_within`: 2.6 codes after two passes, 4.4 after ten):
  each tile mode at each edge, on a layer and on a backdrop of even and odd size
  (`a_layers_blur_extends_its_content_at_its_edges`, `a_backdrops_blur_extends_the_attachment_at_its_edges`), a rect
  under two unequal sigmas, a period longer than the viewport, and a step at sigma 100 on 10;
  `an_animated_sigma_draws_one_width_across_each_halving` and
  `a_panel_sliding_over_still_content_draws_the_same_pixels`.
- `flui-engine`, `sliding_panels_draw_into_the_textures_of_the_frame_before`: no texture is created while blurred
  panels slide inside the attachment.
- GPU time on Direct3D 12 on an integrated and a discrete GPU, before and after: "More information".

## Pros and cons of the options

### 1. Keep the three routes

- Good, because nothing changes, and a blur of sigma 5 runs two passes.
- Bad, because the cost peaks at 66 fetches a pixel where interfaces blur most, and the pyramid draws up to 3.6 codes
  off the Gaussian.

### 2. Halve per axis, blur, double back a level at a time

- Good, because the binomial halving and the doubling are each one kind of fetch, their variances are exact fractions,
  and repeated they converge to smooth kernels: the error falls with depth where one enlargement's grows.
- Good, because the scheme ships: Vello decimates each axis while its variance is over 4 texels²
  (`linebender/vello@b14c41d4efb5 vello_common/src/filter/gaussian_blur.rs:183-219`). Its least sigma is 0.79, at
  which a step moves by up to 2 codes across the grid; 1.5 keeps that under 0.9.
- Bad, because of the passes above.

### 3. Halve and enlarge once

- Good, because it saves the doublings but one: 3 passes fewer at sigma 40.
- Bad, because one bilinear enlargement from texels of 16 pixels shows them: the error reaches 1.0 code and a step
  wobbles by 1.8 codes at sigma 64, against 0.2 and 0.25.
- Skia and Impeller do this. Skia rescales to a sigma of at most 4 (`src/core/SkBlurEngine.h:194`); Impeller scales in
  one step to the nearest power of two that leaves a sigma about 4, at least 1/16
  (`entity/contents/filters/gaussian_blur_filter_contents.cc:754-779`), and its comments name the shimmer that
  bounds it.

### 4. Dual Kawase at every sigma

- Good, because its passes are the fewest for their width: 2 a level and no Gaussian.
- Bad, because its shape is off by 1.8 to 3.6 codes, worst at the ends of each depth, and shallower pyramids are
  farther off; the tap offset that reaches between two depths pulls its fetches apart.
- Bad, because it costs 12 fetches a pixel at any depth, most of them the last doubling's eight.

### 5. A recursive Gaussian in compute

- Good, because its cost does not depend on sigma and it needs no reduced grid (Nehab et al., §4).
- Bad, because each row is a dependency chain: it takes causal and anticausal passes over tiles, each reading and
  writing every texel, which is more than three fetches a pixel; WebGL2 and OpenGL ES 3.0 cannot run it.

### 6. The mip chain

- Good, because the read is one trilinear fetch.
- Bad, because a level of a mip chain is a box, whose edges the fetch shows as blocks, and a sigma between two levels is
  a sum of two widths, not a width between.

## More information

- The candidates over a step at every phase of the grid, codes of 255, the error and then the wobble between phases:

  | Sigma | Three routes | Option 2 | Option 3 |
  |---|---|---|---|
  | 3.3 | 0.5, 0 | 0.42, 0.79 | 0.42, 0.79 |
  | 5 | 0.64, 0 | 0.11, 0.21 | 0.11, 0.21 |
  | 10 | 0.65, 0 | 0.14, 0.14 | 0.43, 0.65 |
  | 16 | 3.55, 0.53 | 0.21, 0.26 | 0.78, 1.50 |
  | 32 | 3.33, 0.23 | 0.21, 0.25 | 0.91, 1.73 |
  | 64 | 3.29, 0.17 | 0.21, 0.24 | 1.02, 1.84 |

- GPU time on Direct3D 12 at 1920 by 1080 in milliseconds, the three routes and then this one, the median of three
  runs of 120 frames; `cards` are 24 panels, each with a backdrop blur of its own:

  | Scene | Sigma | Intel UHD 770 | NVIDIA RTX 3070 Ti |
  |---|---|---|---|
  | the whole window | 2 | 8.9, 7.9 | 0.50, 0.28 |
  | | 5 | 15.9, 3.1 | 0.76, 0.22 |
  | | 10 | 27.5, 2.8 | 1.31, 0.21 |
  | | 20 | 3.0, 2.7 | 0.22, 0.21 |
  | | 40 | 3.1, 2.7 | 0.23, 0.21 |
  | cards | 2 | 10.3, 6.1 | 0.98, 0.71 |
  | | 5 | 18.4, 6.3 | 1.47, 0.91 |
  | | 10 | 36.0, 7.1 | 2.44, 1.23 |
  | | 20 | 13.1, 9.7 | 1.94, 1.66 |
  | | 40 | 20.0, 12.5 | 2.50, 2.02 |

  The discrete GPU lowers its clock between light frames, so its rows of the whole window are at one clock and those
  of the cards at sigma 20 and 40 at close ones, each scene run alone. The passes a middle sigma gains cost the
  processor: the 24 cards at sigma 10 take 146 render passes for 74, and 2.2 ms of encoding for 1.3 on the discrete
  GPU's run, where the whole frame went from 4.1 ms to 3.8.
- Revisit when a phone's timing shows the passes to cost more than the fetches they save. One enlargement by the cubic
  B-spline, four bilinear fetches a pixel (Sigg and Hadwiger), would replace every doubling: it is as smooth as the
  doublings, whose limit is that spline's family, at 4 fetches a pixel in place of 1.33 and `l - 1` passes fewer.
