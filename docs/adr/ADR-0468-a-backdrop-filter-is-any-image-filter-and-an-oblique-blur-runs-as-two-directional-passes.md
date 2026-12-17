# ADR-0468: A backdrop filter is any image filter, and an oblique blur runs as two directional passes

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (a frame's image filters lower onto one render graph: a backdrop's chain lowers there too),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (§5, a sigma is
  a length in the node's space mapped to a `DeviceKernel`: the oblique kernel is that map's result)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A backdrop filter accepts a Gaussian blur or a transform; `Compose`, `Matrix`, `ColorAdjust`, morphology and a LUT record `UnsupportedBackdropFilter` | `crates/flui-engine/src/painter/backdrop.rs:84-96` |
| A backdrop blur under a rotation or shear records `UnsupportedBackdropFilter`; under an axis-preserving map it scales sigma per axis | `painter/backdrop.rs:158-178` |
| A foreground blur takes its sigma as device pixels and ignores the transform, so an anisotropic blur keeps the device axes under a rotation | `layers/dispatcher/state_stack.rs:301-310` |
| A foreground filter's input is the preimage of the viewport through the chain, built pass by pass | `painter/image_filter.rs:80-131` |
| A backdrop reads its output grown by the blur's reach, cut to the attachment; a tap past the attachment reads transparency, and `ImageFilter::blur` defaults to `Decal` | `painter/backdrop.rs:405-418`, `crates/flui-painting/src/paint/effects.rs:770-776` |

So frosted glass with a tint (a blur composed with a colour matrix) cannot be drawn as one
backdrop, a rotated card cannot blur what lies under it, and the two filter paths disagree on
what a sigma means under a transform.

The question: which filters may a backdrop run, and how does a blur follow a transform that does
not keep the axes?

## Decision drivers

- **One filter vocabulary:** what a layer may filter, the backdrop may filter.
- **A blur is its stated kernel under any affine map,** on both paths.
- **Cost stays separable:** O(σ) taps per pixel, not O(σ²).
- **The input of a backdrop is the preimage of its output,** as a layer filter's is.

## Considered options

1. Keep the backdrop to a blur or a transform, and refuse a rotation.
2. Any chain on the backdrop, and an oblique blur by resampling into the blur's axes, blurring
   there and resampling back.
3. Any chain on the backdrop, and an oblique blur as two one-dimensional passes along the
   x axis and a sheared axis, the decomposition of Geusebroek, Smeulders and van de Weijer, "Fast
   anisotropic Gauss filtering" (IEEE Transactions on Image Processing 12(8), 2003).
4. Any chain, and an oblique blur as one two-dimensional kernel.

## Decision

Chosen option: 3, because it draws the exact anisotropic Gaussian with two separable passes and no
resample, where option 2 filters the image twice more and softens it, and option 4 costs O(σ²)
taps.

### §1. A backdrop runs the layer's chain

The backdrop's copy is the input of the same planner a layer filter uses (`queue_image_filter`'s
demand and support walk, ADR-0429): every `ImageFilter` a layer accepts, a backdrop accepts. The
read rect is the preimage of the output through the chain, cut to the attachment, and the
`UnsupportedBackdropFilter` reasons for a filter kind go; the reason for a non-finite sigma stays.

### §2. An oblique blur is two directional passes

A blur's sigma maps to the device through ADR-0447 §5's `DeviceKernel`, whose covariance under a
rotation or shear is not diagonal. The engine runs it as a pass along the device x axis and a pass
along the sheared direction the decomposition gives, each a one-dimensional Gaussian with the
decomposition's sigma; an axis-preserving map keeps today's two axis passes. The same lowering
serves a layer filter and a backdrop, and `DeviceKernel::is_exact` is true for every affine map.

### §3. The edge is the filter's tile mode

A tap past the attachment reads by the filter's tile mode: `Decal` reads transparency, as today,
and `Clamp`, `Repeat` and `Mirror` read the attachment's edge, wrap or reflection, where today the
pad reads transparency for every mode (`painter/backdrop.rs:405-418`). `ImageFilter::blur` keeps
`Decal`, and its documentation says that a backdrop blur with it fades at the window's edge and
that `Clamp` does not. A blur's reach for a periodic mode covers one period of its input, so a
wrapped tap never reads past the copied rect.

### Consequences

- Good, because tinted, morphological and composed backdrops draw in one filter, and glass at
  the window edge can keep its colour.
- Good, because a blur under a rotation draws the stated kernel on both paths, at separable cost.
- Bad, because a backdrop's chain may read farther than a blur alone, and so copies more.
- Bad, because the sheared pass samples off the texel grid and filters bilinearly.

### Confirmation

- A readback test: a backdrop `Compose(Matrix, Blur)` over an asymmetric four-channel image equals
  the same chain as a layer filter over a captured copy.
- A readback test: a blur of sigma (12, 3) under a 30-degree rotation, on a layer and on a
  backdrop, matches a reference two-dimensional Gaussian with the rotated covariance within one
  8-bit step, and its damage stays inside the closure's reach.
- A readback test: a backdrop blur with `TileMode::Clamp` at the attachment's edge keeps the edge
  colour's alpha at 1; with `Decal` it falls toward 0.
- `rg UnsupportedBackdropFilter crates/flui-engine/src/painter/backdrop.rs` finds only the
  non-finite reason.

## Pros and cons of the options

### 1. Blur or transform only

- Good, because nothing changes.
- Bad, because a tinted glass needs two layers and a rotated card refuses its blur.

### 2. Resample into the blur's axes

- Good, because the blur itself stays axis-aligned.
- Bad, because two more resamples soften the result and cost two more full passes.

### 3. Two directional passes

- Good, because it is the exact kernel at separable cost, and one lowering serves both paths.
- Bad, because the sheared pass samples bilinearly between texels.

### 4. One 2D kernel

- Good, because it is exact and simple.
- Bad, because its cost is O(σ²) per pixel.
