# ADR-0468: A backdrop filter runs any image filter chain, planned against the live attachment

- **Status:** Implemented (2026-12-18)
- **Superseded-by:** [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)
  §5 and §8 for the kernels, the stated lengths and the device lengths §1 refused only: each of them is
  drawn
- **Date:** 2026-12-16
- **Revised:** 2026-12-30: a colour matrix that ends a chain may be applied by the quad of the pane.
- **Related:** [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (a backdrop's stages come from `backdrop::Geometry::plan`, which the lowering and replay both
  call: this record widens that plan's filter, not its owner),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (§5, a filter's
  lengths map to the device through one function, with a box around a turned morphology)
- **Revised:** 2026-12-24: §1 has a backdrop and a chain draw every kernel, since ADR-0447 §5's bounding
  kernel is built and a filter's lengths are finite by their type; it refused a kernel the device axes do
  not hold, a stated length out of range and a device length an `f32` cannot hold; 2026-12-26: §1 has a
  blur off the device axes drawn as stated (ADR-0447 §5)

## Context and problem statement

Before this record:

| Fact | Evidence |
|---|---|
| A backdrop filter accepted a Gaussian blur or a transform; `Compose`, `Matrix`, `ColorAdjust`, morphology and a LUT recorded `UnsupportedBackdropFilter` | `painter/backdrop.rs`, its `BackdropEffect` with `blur_effect` and `resample_effect` |
| The same error also carried host floors: a surface format outside RGBA8, BGRA8 and Rgba16Float, a non-finite sigma, a rotation or shear under a blur | `painter/backdrop.rs` |
| A backdrop's sizes, copy and stages come from `BackdropGeometry::plan`, called at lowering and at replay against the attachment's live backing, which can differ from the frame size during a resize | ADR-0429 (the backdrop row and the paragraph under the stage table), `crates/flui-engine/src/graph/frame.rs` |
| A layer filter's chain is planned at recording from the viewport by `queue_image_filter`, through each step's `required_input` and `output_support` in `record/command_ir/filter.rs` | `painter/image_filter.rs` |
| A layer's `Compose` lowered every step's lengths through the layer's matrix alone, so a blur after a magnifier blurred by its unscaled sigma, and it held no limit on the chain's length or nesting | `flatten_compose` (`layers/dispatcher.rs`) |

So frosted glass with a tint, a blur composed with a colour matrix, needed two backdrop layers
and two copies of the same rect, and a morphology or a LUT on the backdrop could not be drawn.

CSS Filter Effects 2 gives `backdrop-filter` the full filter list that `filter` takes
(drafts.csswg.org/filter-effects-2, "backdrop-filter").

The question: which filters may a backdrop run, and where is its chain planned?

## Decision drivers

- **One filter vocabulary:** what a layer may filter, the backdrop may filter.
- **One copy per backdrop,** whatever its chain.
- **The plan reads the live attachment,** so a resize never copies past the acquired image.
- **One owner of a backdrop's geometry,** as ADR-0429 already makes `backdrop::Geometry::plan`.

## Considered options

1. Keep the backdrop to a blur or a transform.
2. Plan the backdrop's chain at recording through the layer filter's planner, `queue_image_filter`.
3. Plan the chain in `backdrop::Geometry::plan`, at lowering and replay against the live
   backing, with each step's demand and support taken from the same per-step functions the
   layer planner uses.
4. Keep one filter per backdrop, and draw a chain as several stacked backdrop layers.

## Decision

Chosen option: 3. The backdrop's read rect is cut to the attachment's live backing, which
recording does not know (option 2 copies past the image during a resize). Option 4 copies the
same rect once per step.

### §1. What a backdrop accepts, and the lengths of each step

A backdrop accepts every `ImageFilter` a layer filter accepts, a `Compose` chain included. One
function lowers a filter to device passes for both paths, `record::filter_chain::lower`:

```rust
pub(crate) fn lower<A: smallvec::Array<Item = ImageFilterPass>>(
    filter: &ImageFilter,
    matrix: &[f64; 16], // the filter's space to device pixels
    out: &mut SmallVec<A>,
) -> Result<DrawnKernels, filter_chain::Refusal>;
```

- **The lengths map.** A filter's lengths are its layer's on both paths (ADR-0447 §5), so the map of
  its lengths starts as the linear part of `matrix`. Each `Transform` leaf composes its content map
  onto the lengths of the leaves after it, in the order the leaves run, on both paths: a blur of 4
  after a 2x magnifier is 8 device pixels, and so is a dilation of 4.
- **A stated length** is a `FilterLength`, finite and not negative by construction (ADR-0447 §8). No
  length is refused: a device length past the greatest a pass draws is that greatest
  (`BlurAxis::MAX_SIGMA`, `MAX_MORPHOLOGY_RADIUS`), and one too small for an `f32` is zero.
- **A blur is drawn as stated, and every other kernel on the device axes.** `ImageFilter::device_sigma`
  and `ImageFilter::device_radius` (ADR-0447 §5) give each leaf its two device lengths, and a blur how its
  axes go together, which takes a kernel turned or sheared off them along an oblique line. A morphology
  the device axes do not hold under the lengths map is drawn by the box that bounds it.
- **Typed refusals.** A chain of more than `filter_chain::MAX_STEPS` (16) leaves and one nested
  deeper than `filter_chain::MAX_DEPTH` (8) compositions are refused on both paths, as are a
  sampling with no lowering and a `Transform` step that takes the lengths map past the finite range
  (`GeometryError::NonFinite`). A layer filter records each as a `RecordError`. A backdrop refuses the
  first three and a surface format outside RGBA8, BGRA8 and Rgba16Float with
  `UnsupportedBackdropFilter`. Each is decided at recording, before any rect is planned,
  and leaves its layer out of a frame that otherwise draws (ADR-0463 §2).

### §2. Where the chain is planned

`backdrop::Geometry::plan` (`painter/backdrop/plan.rs`) stays the one planner of a backdrop,
called at lowering and at replay. It cuts the output to `min(viewport, backing)`, walks the
chain backwards from it through each step's `required_input`, the functions
`record/command_ir/filter.rs` gives the layer planner, and cuts the read to the same rect.
Reads whose composed demand leaves the frame range (2^24 on an edge) are refused with
`GeometryError::Unrepresentable`. The copy is that rect, made once, with a transparent halo
where a moving step reads past it. A step that colours transparency (a colour matrix with a
positive alpha offset, a LUT that changes transparent black) or a blur whose tile mode is not
`Decal` draws over its whole demand, so a chain whose earlier steps carry nothing of the
attachment still draws it, from a copy that is transparency alone. Each step is one stage in
ADR-0429's backdrop row, its targets sized by `pass_target_sizes` (`graph/frame.rs`), which the
layer chain's lowering shares; replay encodes the steps through `filters::sheet::StepEncoder`, the
encoder of a layer chain's steps, those of the runs of one capture together (ADR-0230), and the
composite reads the last. A colour matrix that ends the
chain of a pane mixed by `SrcOver` is no stage where the quad can apply it (ADR-0230). Only the last step's blur
ends at reduced resolution, which the composite samples bilinearly, as a lone blur does.

A layer filter and a backdrop charge the frame by one model, `graph::frame::chain_cost`: the
passes' work and objects, with a backdrop's copy held beside them. Their textures are the layer
pool's loans, which the memory ledger counts (ADR-0461).

### §3. Forms replaced

`BackdropEffect`, `blur_effect` and `resample_effect` (`painter/backdrop.rs`,
`record/command_ir.rs`) became the chain's steps and are gone, as are the layer's
`flatten_compose` (`layers/dispatcher.rs`) and the backdrop's own admission. The scene's damage
closure (`flui-layer`'s `damage/closure.rs`) reaches and spreads a kernel by the lengths the
same composition gives it.

### Consequences

- Good, because tinted, morphological and composed backdrops draw from one copy.
- Good, because the backdrop keeps one planner, and a resize keeps the copy inside the backing.
- Good, because a blur or morphology after a transform step takes the lengths that step maps
  it to, on both paths.
- Bad, because a chain may read farther than a blur alone, and so copies more.
- Bad, because a layer `Compose` past 16 steps or 8 nested compositions, which was drawn before, is now
  refused.
- Bad, because a kernel the device axes do not hold is drawn by the box that bounds it, and not along
  its own axes (ADR-0447 §5).

### Confirmation

- `a_backdrop_chain_equals_the_layer_chain`: a backdrop `Compose(Matrix, Blur)` with unequal
  sigmas over an asymmetric image equals the same chain as a layer filter;
  `moving_steps_draw_on_the_backdrop_as_on_the_layer` does so for two moving steps, a blur
  between them, and an unequal kernel after a magnifier.
- `a_backdrop_chain_records_one_copy`: a colour step, a blur and a dilation take the texture
  copies of a lone blur.
- `a_backdrop_chain_matches_its_f64_oracle`: a backdrop `Compose(Matrix, Blur)` and
  `Compose(Matrix, Dilate)` over premultiplied RGBA whose four channels vary unequally along
  each axis, under the identity, `scale(2, 0.5)`, a turn with an even scale and a quarter turn
  of `scale(3, 1)`, equal an f64 model of the matrix (its lobes clamped to `0..=1`, alpha
  included) and the kernel at the mapped per-axis lengths.
- `a_blur_after_a_magnifier_blurs_by_the_magnified_sigma`: on both paths a blur of 4 after a 2x
  magnifier matches a blur of 4 before it;
  `compose_transform_then_blur_blurs_by_the_composed_scale_on_the_layer_path` and
  `transform_steps_compose_lengths_in_their_order` pin the lowered lengths;
  `a_kernel_after_a_magnifier_spreads_by_the_magnified_lengths` the damage closure's.
- `backdrop_resize_attachment_coordinates` runs a two-step chain beside the lone blur and
  copies no texel past the backing.
- `a_blur_after_a_rotating_transform_step_keeps_its_slant`,
  `a_morphology_under_a_turn_draws_the_box_around_it`,
  `a_blur_off_the_device_axes_is_the_stated_gaussian`,
  `a_kernel_under_a_shear_takes_the_shear_in`,
  `a_kernel_is_drawn_by_its_lengths_under_the_map_above_it` and
  `quarter_turn_backdrops_match_baked_axes` hold §1's kernel rule;
  `a_backdrop_compose_past_the_step_limit_is_refused_before_planning` and
  `a_chain_past_its_bounds_is_refused` its limits;
  `a_length_past_what_a_pass_draws_is_the_greatest_it_draws` and
  `a_backdrop_blur_past_the_greatest_sigma_is_drawn_at_it` its greatest lengths.
- `a_backdrop_chain_whose_reads_sum_past_the_frame_range_is_refused`,
  `a_flooding_step_draws_all_that_is_asked_of_it`,
  `only_the_last_step_of_a_chain_ends_reduced` and
  `a_backdrop_chain_reduces_only_its_last_blur` hold §2's plan.
- `competing_effect_errors_and_limits_recover` refuses a backdrop through a chain past `MAX_STEPS`,
  and `rg "Gaussian blur or a transform" crates` finds nothing.

## Pros and cons of the options

### 1. Blur or transform only

- Good, because nothing changes.
- Bad, because a tinted glass needs two layers and two copies.

### 2. Plan at recording

- Good, because both paths share one planner.
- Bad, because recording does not know the backing, so a resize copies past it.

### 3. Plan in `backdrop::Geometry::plan`

- Good, because the one owner ADR-0429 names keeps the plan, with the per-step functions shared.
- Bad, because the lowering and replay both walk the chain.

### 4. Stacked backdrops

- Good, because no code changes.
- Bad, because each step copies the same rect again.
