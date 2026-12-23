# ADR-0503: A blur halves its input to a sigma of 1.5 to 3.3 texels, and one route draws every sigma

- **Status:** Proposed (2026-12-23)
- **Date:** 2026-12-23
- **Related:**
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (every pass of a blur writes a target the frame graph binds),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) §6 (the bound on a blur's
  reach that the paint walk keeps),
  [ADR-0468](ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md)
  (a backdrop's chain is planned backwards from its output)
- **Sources:** `google/skia@a6d4367a961e`, `flutter/flutter@5aa48fd726ce` (`engine/src/flutter/impeller`),
  `linebender/vello@b14c41d4efb5`; Bjørge, "Bandwidth-Efficient Rendering" (SIGGRAPH 2015); Nehab, Maximo, Lima
  and Hoppe, "GPU-Efficient Recursive Filtering and Summed-Area Tables" (SIGGRAPH Asia 2011)

## Context and problem statement

`flui-engine` draws a blur by one of three routes (`record::stage_geometry::blur_route`), which
`flui-painting` chooses between for the engine and the damage closure (`ImageFilter::desired_kawase_levels`,
`blur_downsample_levels`):

| Sigma in device pixels | Route | Texture fetches a pixel | Largest error of a step, codes of 255 |
|---|---|---|---|
| up to 12, or a `Repeat` or `Mirror` edge, or axes more than 1.5 apart up to about 11.8 | two Gaussian passes at full size, radius up to 36 | 14 at sigma 1.5, 22 at 3, 34 at 5, 66 at 10 | 0.65 |
| 12 to 66.4 on both axes | a Dual Kawase pyramid of 3 to 5 levels | 12.1 to 12.3 | 1.8 to 3.6 |
| any other | the input halved until the radius is 36 or less, two Gaussian passes, one bilinear enlargement | up to 23 | under 2 |

The common blurs of an interface are the dearest: a material of sigma 10 behind an app bar costs 66 fetches a
pixel, and one of sigma 30 costs 12. The three routes keep three rules in agreement, the pyramid's variance is
two coefficients fitted to what it draws, and the shape it draws is the farthest from a Gaussian of all. Which
one route draws every sigma, at a bounded cost and within a code of 255 of the Gaussian?

The errors are of a step from 0 to 255 against the integral of the Gaussian, at the worst phase of the step
against the reduced texels, computed in `f64`; a pass's rounding to eight bits is apart from them.

## Decision drivers

- Fetches a pixel, which a blur's GPU time follows on an integrated GPU and a phone.
- The picture: a blur within one code of the Gaussian it names, and content that moves under it, or a panel
  that moves over content, changes no pixel by a code for the reduced grid's sake (flutter/flutter#140193 is that
  shimmer).
- An animated sigma crosses no change of route a person can see.
- One rule for the engine, the paint walk's reach and the damage closure.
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
sigma and a kernel whose variance is exact.

### 1. An axis is halved while 1.5 texels of sigma are left

`flui_painting::paint::BlurAxis::of(sigma)` holds an axis' halvings and the sigma left for the Gaussian:

- One level of the way down and up adds `0.75 + 0.75` texels² of variance in the texels it starts from: the
  halving weighs four texels by `[1 3 3 1] / 8`, and the doubling weighs two by `[3 1] / 4`. So a level leaves
  `(v - 1.5) / 4` texels² of the variance `v` it is given.
- An axis takes a further level while that leaves a sigma of 1.5 texels or more. The first level comes at a sigma
  of 3.24 device pixels, and the sigma left is under 3.24 at every level, so the Gaussian reads at most
  `MAX_BLUR_RADIUS` = 10 texels on each side.
- A sigma past `MAX_BLUR_SIGMA` is drawn as that one, as `MAX_MORPHOLOGY_RADIUS` bounds a morphology: nine levels
  hold the kernel inside 10 texels up to 1744 device pixels, and `MAX_BLUR_SIGMA` is 1600.

The axes are independent: a blur of `(100, 10)` halves one five times and the other twice, and the tile mode
chooses nothing. `ImageFilter::desired_kawase_levels`, `kawase_tap_offset`, `blur_kernel_sigma`,
`blur_kernel_radius`, `blur_downsample_levels`, `blur_reduced_sigma` and `blur_renderer_reach` leave: a
`BlurAxis` answers `halvings()` and `reach()`.

### 2. The kernel is weighed on the CPU and has the variance it is given

`filters::blur::Kernel` solves the sigma whose Gaussian, cut at three of the asked sigma and normalized over
whole texels, has the variance asked for, and pairs neighbouring texels for one bilinear fetch each. The pass takes
its centre weight and five pairs as uniforms, so the shader computes no exponential, and its loop has a constant
bound, which a compiler unrolls: a bound taken from a uniform or an instance costs 1.5 to 3 times as much on the
hardware this engine is timed on. A fragment whose whole kernel lies inside the content takes the paired fetches;
one near an edge weighs texel by texel under the tile mode.

### 3. The passes

For `l` levels, the larger of the two axes':

- `l` halvings, four bilinear fetches each at 0.75 texels from the centre along a halved axis. The first
  addresses the tile mode over the content, and writes its extension over the frame.
- The two Gaussian passes at the reduced size.
- `l` doublings, one bilinear fetch each. A caller that composites the result bilinearly leaves the last to its
  composite (`BlurTerminal::Reduced`), which then reads a result of half the size at most.

A blur with no level is the two Gaussian passes at full size.

### 4. A blurred frame starts and ends on its reduced texels

Both planners, a layer's and a backdrop's, grow the frame of a blur outward to a multiple of `2^halvings` device
pixels of the root along each axis (`BlurAxis::texel`). Every halving is then of an even size, each reduced texel
covers the same device pixels in every frame, and a panel that moves over still content reads the same texels. Today
the layer's planner does so and the backdrop's anchors the grid to the corner of what it reads.

### 5. The reach is the passes' own

`BlurAxis::reach()` is `2^h · r + 3 · (2^h - 1)` device pixels for `h` halvings and a Gaussian of `r` texels: the
kernel's, and 1.5 texels of each level on the way down and up. The engine's planners, `flui-layer`'s damage closure
and the paint walk's bound (ADR-0447 §6) take it. It is at most `5 · sigma + 1`, where the pyramid's was up to 9.8 times
its sigma.

### Failure paths

- *A frame that grows past the device's texture limit* on its way to the grid is refused as one that was past it is:
  `RecordError::Limit` for a layer and `Error::PreparedResourceLimit` for a backdrop, and the layer is left out of
  its frame (ADR-0463 §2).
- *A sigma that is not finite* is refused before a plan is made, as today; `BlurAxis::of` takes one that is not
  positive as no blur along that axis.

### Consequences

- Good, because a blur costs 7.5 fetches a pixel at sigma 3.3 to 6.6, 3.9 to 13.2 and under 3 past it, where it costs 22
  to 66 and then 12.
- Good, because the largest error of a step is under half a code for every sigma past 2, and moving a step across the
  reduced grid changes a pixel by under 0.8 of a code.
- Good, because one rule holds the picture, the damage and the paint walk's reach, and three functions and two fitted
  coefficients go.
- Good, because the kernel's reach no longer steps where a pyramid takes over.
- Bad, because a blur of sigma 3.3 to 12 runs 4 or 6 render passes where it ran 2, and one of 26 to 66 runs 8 to 12
  where it ran 6 to 10. The passes past the first are a quarter of the frame and less. A tile-based GPU pays for each
  pass it loads and stores; no phone has been timed.
- Bad, because each pass rounds to the format of its target: in an 8-bit target a deep blur rounds up to 14 times.
- Neutral, because a sigma up to 3.24 draws at full size as before, with fewer instructions.
- Neutral, because a path's shadow keeps its own rule for the size of its texel (`ShadowTile::plan`): its mask is
  drawn at the reduced size and never halved.

### Confirmation

- `flui-painting`: a test over every sigma from 0.3 to `MAX_BLUR_SIGMA` holds §1's bounds (the kernel within
  `MAX_BLUR_RADIUS`, the halvings growing with sigma), and one that the variances of the levels and the kernel sum to
  `sigma²`.
- `flui-engine`: a kernel of any sigma sums to one and has its variance within 0.1 %; a step blurred on the GPU at
  each sigma, at every phase of the grid and under each tile mode, is within 2 codes of the Gaussian in `f64`; the
  existing `an_animated_sigma_draws_one_width_across_each_route_change`, `a_blur_of_sigma_100_on_10_draws_both_sigmas`,
  `a_halved_blur_tiles_at_its_content` and `a_backdrop_chain_matches_its_f64_oracle` hold.
- `flui-engine`: the fetches of a blur over every sigma and tile mode stay within 8 a pixel past sigma 3.24, and its
  passes within `2 · halvings + 2`.
- `flui-layer`: what a pass reads stays inside `read_closure` for every tile mode, sigma and scale.
- GPU time on Direct3D 12 on an integrated and a discrete GPU, before and after, at sigma 2, 5, 10, 20 and 40.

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
  which a step moves by up to 2 codes across the grid; 1.5 keeps that under 0.8.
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
- Bad, because its shape is off by 1.8 to 3.6 codes where it is used today, worst at the ends of each depth, and
  shallower pyramids are farther off; the tap offset that reaches between two depths pulls its fetches apart.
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

  | Sigma | Today | Option 2 | Option 3 |
  |---|---|---|---|
  | 3.3 | 0.5, 0 | 0.42, 0.79 | 0.42, 0.79 |
  | 5 | 0.64, 0 | 0.11, 0.21 | 0.11, 0.21 |
  | 10 | 0.65, 0 | 0.14, 0.14 | 0.43, 0.65 |
  | 16 | 3.55, 0.53 | 0.21, 0.26 | 0.78, 1.50 |
  | 32 | 3.33, 0.23 | 0.21, 0.25 | 0.91, 1.73 |
  | 64 | 3.29, 0.17 | 0.21, 0.24 | 1.02, 1.84 |

- Revisit when a phone's timing shows the passes to cost more than the fetches they save: option 3 between two levels
  of a deep blur trades one for the other.
