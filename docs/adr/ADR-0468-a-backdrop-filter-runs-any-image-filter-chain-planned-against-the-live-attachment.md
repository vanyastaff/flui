# ADR-0468: A backdrop filter runs any image filter chain, planned against the live attachment

- **Status:** Accepted (2026-12-18)
- **Date:** 2026-12-16
- **Related:** [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (a backdrop's stages come from `BackdropGeometry::plan`, which the lowering and replay both
  call: this record widens that plan's filter, not its owner),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (§5, a filter's
  lengths map to the device through one function, with a bounding kernel under a turn; until
  it is built, the kernel a turn moves off the device axes is refused here)

## Context and problem statement

Before this record:

| Fact | Evidence |
|---|---|
| A backdrop filter accepted a Gaussian blur or a transform; `Compose`, `Matrix`, `ColorAdjust`, morphology and a LUT recorded `UnsupportedBackdropFilter` | `painter/backdrop.rs`, its `BackdropEffect` with `blur_effect` and `resample_effect` |
| The same error also carried host floors: a surface format outside RGBA8, BGRA8 and Rgba16Float, a non-finite sigma, a rotation or shear under a blur | `painter/backdrop.rs` |
| A backdrop's sizes, copy and stages come from `BackdropGeometry::plan`, called at lowering and at replay against the attachment's live backing, which can differ from the frame size during a resize | ADR-0429 (the backdrop row and the paragraph under the stage table), `crates/flui-engine/src/graph/frame.rs` |
| A layer filter's chain is planned at recording from the viewport by `queue_image_filter`, through each step's `required_input` and `output_support` in `record/command_ir/filter.rs` | `painter/image_filter.rs` |
| A layer's `Compose` lowered every step's lengths through the layer's matrix alone, so a blur after a magnifier blurred by its unscaled sigma | `flatten_compose` (`layers/dispatcher.rs`) |

So frosted glass with a tint, a blur composed with a colour matrix, needed two backdrop layers
and two copies of the same rect, and a morphology or a LUT on the backdrop could not be drawn.

CSS Filter Effects 2 gives `backdrop-filter` the full filter list that `filter` takes
(drafts.csswg.org/filter-effects-2, "backdrop-filter").

The question: which filters may a backdrop run, and where is its chain planned?

## Decision drivers

- **One filter vocabulary:** what a layer may filter, the backdrop may filter.
- **One copy per backdrop,** whatever its chain.
- **The plan reads the live attachment,** so a resize never copies past the acquired image.
- **One owner of a backdrop's geometry,** as ADR-0429 already makes `BackdropGeometry::plan`.

## Considered options

1. Keep the backdrop to a blur or a transform.
2. Plan the backdrop's chain at recording through the layer filter's planner, `queue_image_filter`.
3. Plan the chain in `BackdropGeometry::plan`, at lowering and replay against the live backing,
   with each step's demand and support taken from the same per-step functions the layer planner
   uses.
4. Keep one filter per backdrop, and draw a chain as several stacked backdrop layers.

## Decision

Chosen option: 3. The backdrop's read rect is cut to the attachment's live backing, which
recording does not know (option 2 copies past the image during a resize). Option 4 copies the
same rect once per step.

### §1. What a backdrop accepts, and the lengths of each step

A backdrop accepts every `ImageFilter` a layer filter accepts, a `Compose` chain included. One
function lowers a filter to device passes for both paths,
`record::filter_chain::lower_filter_chain`:

```rust
pub(crate) fn lower_filter_chain<A: smallvec::Array<Item = ImageFilterPass>>(
    filter: &ImageFilter,
    lengths: glam::DMat2, // the map of the filter's lengths to device pixels
    matrix: &[f64; 16],   // the filter's space to device pixels
    out: &mut SmallVec<A>,
) -> Result<(), ChainRefusal>;
```

- **The lengths map.** A backdrop's lengths are its layer's, so its base map is its transform's
  linear part. A layer filter's lengths are device pixels until ADR-0447 §5 is built, so its
  base is the identity. Each `Transform` leaf composes its content map onto the lengths of the
  leaves after it, on both paths: a blur of 4 after a 2x magnifier is 8 device pixels.
- **A kernel the device axes hold.** A blur draws with the device sigmas of its covariance
  `L · diag(σx², σy²) · Lᵀ` where its off-diagonal term is zero within roundoff: a map that
  keeps or quarter-turns the axes, and an even blur under any turn of an even scale. A
  morphology draws where the map keeps or quarter-turns the axes, with the radii
  `r·(|L00| + |L01|)` and `r·(|L10| + |L11|)`. Any other kernel is refused with
  `TURNED_KERNEL`, never drawn along snapped axes, until ADR-0447 §5's bounding kernel is built.
- **Typed refusals.** A backdrop refuses with `UnsupportedBackdropFilter` a surface format
  outside RGBA8, BGRA8 and Rgba16Float, a length that is not finite or is negative, a sampling
  with no lowering, a turned kernel, a chain of more than `MAX_FILTER_CHAIN_STEPS` (16) leaves
  and one nested deeper than `MAX_FILTER_CHAIN_DEPTH` (8) compositions; a device length past
  what an `f32` uniform holds is `GeometryError::Unrepresentable`. A layer filter records the
  same refusals as `RecordError`. Each is decided at recording, before any rect is planned.

### §2. Where the chain is planned

`BackdropGeometry::plan` (`painter/backdrop/plan.rs`) stays the one planner of a backdrop,
called at lowering and at replay. It cuts the output to `min(viewport, backing)`, walks the
chain backwards from it through each step's `required_input`, the functions
`record/command_ir/filter.rs` gives the layer planner, and cuts the read to the same rect. The
copy is that rect, made once, with a transparent halo where a moving step reads past it. Each
step is one stage in ADR-0429's backdrop row, its targets sized by `pass_target_sizes`
(`graph/frame.rs`), which the layer chain's lowering shares; replay encodes each step through
`filters::chain::apply_chain_step`, the encoder of a layer chain's steps, and the composite
reads the last. A chain whose last step is a blur ends at the blur's reduced resolution and the
composite samples it bilinearly, as a lone blur does.

### §3. Forms replaced

`BackdropEffect`, `blur_effect` and `resample_effect` (`painter/backdrop.rs`,
`record/command_ir.rs`) became the chain's steps and are gone, as is the layer's
`flatten_compose` (`layers/dispatcher.rs`). The scene's damage closure (`flui-layer`'s
`damage/closure.rs`) reaches a kernel by the lengths the same composition gives it.

### Consequences

- Good, because tinted, morphological and composed backdrops draw from one copy.
- Good, because the backdrop keeps one planner, and a resize keeps the copy inside the backing.
- Good, because a blur after a transform step blurs by the lengths that step maps it to, on
  both paths.
- Bad, because a chain may read farther than a blur alone, and so copies more.
- Bad, because a layer `Compose` whose turning transform comes before an anisotropic blur was
  drawn axis-snapped and is now refused, until ADR-0447 §5.

### Confirmation

- `a_backdrop_chain_equals_the_layer_chain`: a backdrop `Compose(Matrix, Blur)` with unequal
  sigmas over an asymmetric image equals the same chain as a layer filter.
- `a_backdrop_chain_records_one_copy`: a colour step, a blur and a dilation take the texture
  copies of a lone blur.
- `a_backdrop_chain_matches_its_f64_oracle`: a backdrop `Compose(Matrix, Blur)` over
  premultiplied RGBA whose four channels vary unequally along each axis, under the identity,
  `scale(2, 0.5)` and a turn with an even scale, equals an f64 model of the matrix (its lobes
  clamped to `0..=1`, alpha included) and the blur at the mapped sigmas.
- `a_blur_after_a_magnifier_blurs_by_the_magnified_sigma`: on both paths a blur of 4 after a 2x
  magnifier matches a blur of 4 before it; `compose_transform_then_blur_blurs_by_the_composed_scale_on_the_layer_path`
  pins the lowered sigma.
- `backdrop_resize_attachment_coordinates` runs a two-step chain beside the lone blur and
  copies no texel past the backing.
- `a_blur_after_a_rotating_transform_step_is_refused_not_axis_snapped`,
  `a_backdrop_morphology_under_a_turn_is_refused_like_a_blur` and
  `quarter_turn_backdrops_match_baked_axes` hold §1's kernel rule;
  `a_backdrop_compose_past_the_step_limit_is_refused_before_planning` and
  `a_chain_past_its_bounds_or_with_a_nonfinite_length_is_refused` its limits.
- `competing_effect_errors_and_limits_recover` refuses a backdrop through a non-finite sigma,
  and `rg "Gaussian blur or a transform" crates` finds nothing.

## Pros and cons of the options

### 1. Blur or transform only

- Good, because nothing changes.
- Bad, because a tinted glass needs two layers and two copies.

### 2. Plan at recording

- Good, because both paths share one planner.
- Bad, because recording does not know the backing, so a resize copies past it.

### 3. Plan in `BackdropGeometry::plan`

- Good, because the one owner ADR-0429 names keeps the plan, with the per-step functions shared.
- Bad, because the lowering and replay both walk the chain.

### 4. Stacked backdrops

- Good, because no code changes.
- Bad, because each step copies the same rect again.
