# ADR-0468: A backdrop filter runs any image filter chain, planned against the live attachment

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (a backdrop's stages come from `BackdropGeometry::plan`, which the lowering and replay both
  call: this record widens that plan's filter, not its owner),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (§5, a filter's
  lengths map to the device through one function, with a bounding kernel under a turn: the
  backdrop's steps use it as a layer's do)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A backdrop filter accepts a Gaussian blur or a transform; `Compose`, `Matrix`, `ColorAdjust`, morphology and a LUT record `UnsupportedBackdropFilter` ("a backdrop filter is a Gaussian blur or a transform") | `crates/flui-engine/src/painter/backdrop.rs:84-96` |
| The same error also carries host floors: a surface format outside RGBA8, BGRA8 and Rgba16Float, a non-finite sigma, a rotation or shear under a blur | `painter/backdrop.rs:73-83,158-178` |
| A backdrop's sizes, copy and stages come from `BackdropGeometry::plan`, called at lowering and at replay against the attachment's live backing, which can differ from the frame size during a resize | ADR-0429 (the backdrop row and the paragraph under the stage table), `painter/backdrop.rs:305-418`, `crates/flui-engine/src/graph/frame.rs:88-93` |
| A layer filter's chain is planned at recording from the viewport by `queue_image_filter`, through each step's `required_input` and `output_support` in `record/command_ir/filter.rs` | `painter/image_filter.rs:76-131,293-298` |
| A backdrop blur already reads past the attachment by its tile mode (`Decal` transparent, `Clamp` the edge) | `painter/backdrop.rs:405-418,689-701`, `crates/flui-engine/src/tests/blur_filter.rs:559-593` |

So frosted glass with a tint, a blur composed with a colour matrix, needs two backdrop layers
and two copies of the same rect. A morphology or a LUT on the backdrop cannot be drawn.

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

### §1. What a backdrop accepts

A backdrop accepts every `ImageFilter` a layer filter accepts, a `Compose` chain included. The
host floors stay typed refusals under `UnsupportedBackdropFilter`: the surface format, a
non-finite length and a sampling the host cannot draw. The reason "a backdrop filter is a Gaussian
blur or a transform" goes. A blur under a rotation or shear keeps today's refusal until ADR-0447
§5's lengths are built; from then a blur or morphology under any map draws by that record's
function on both paths, as a layer's does.

A `Transform` step changes the map for the steps after it. Each step's lengths map through the
transform composed up to that step, on the backdrop and in a layer's `flatten_compose`
(`layers/dispatcher.rs:316-386`), which today maps every step through the layer's matrix alone.

### §2. Where the chain is planned

`BackdropGeometry::plan` stays the one planner of a backdrop, called at lowering and at replay. It
walks the chain backwards from the output through each step's `required_input`, the functions
`record/command_ir/filter.rs` already gives the layer planner, and cuts the result to
`min(viewport, backing)`. The copy is that rect, made once. Each step is one `Filter` stage in
ADR-0429's backdrop row, and the composite reads the last.

### §3. Forms replaced

`BackdropEffect`, `blur_effect` and `resample_effect` (`painter/backdrop.rs`,
`record/command_ir.rs`) become the chain's steps and go. The records that teach the old rule are
rewritten in the same change:
- the engine note of `RenderBackdropFilter` (`crates/flui-objects/src/proxy/backdrop_filter.rs:10-25`);
- `competing_effect_errors_and_limits_recover` (`crates/flui-engine/src/tests/layer_effect.rs`),
  which takes a backdrop `Dilate` as its refused filter and moves to a host floor.

### Consequences

- Good, because tinted, morphological and composed backdrops draw from one copy.
- Good, because the backdrop keeps one planner, and a resize keeps today's behaviour.
- Bad, because a chain may read farther than a blur alone, and so copies more.
- Bad, because the lowering and replay walk a chain where today they size one effect.

### Confirmation

- A readback test: a backdrop `Compose(Matrix, Blur)` over an asymmetric four-channel image equals
  the same chain as a layer filter over a captured copy, and the frame records one backdrop copy.
- A readback test: a backdrop `Compose(Transform(scale 2), Blur(4))` blurs by 8 device px, and
  the same chain as a layer filter does too.
- A resize test: the case of `crates/flui-engine/src/tests/layer_effect.rs:1460-1467` with a
  two-step chain copies no texel past the backing.
- `competing_effect_errors_and_limits_recover` refuses through a host floor, and `rg "Gaussian
  blur or a transform" crates` finds nothing.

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
