# ADR-0465: A canvas draws under a perspective through a projection layer scope

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (§2, a perspective layer's group with a `Projective` pass, supersampled and cut at `W_MIN`:
  reused as it is; §3, a command's own matrix with a perspective row draws nothing: kept, and made
  observable), [ADR-0099](ADR-0099-save-layer-region-and-blend.md) (a save layer's region and
  mode: the scope is a save layer and follows it)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| `Canvas::transform` and `set_transform` take any `Matrix4`, so the type admits a perspective row | `crates/flui-painting/src/canvas/transform.rs:57,66` |
| A command whose matrix has a perspective row collapses the transform: it and its neighbours under that matrix draw nothing, with a `debug` trace only | `crates/flui-engine/src/painter/projective.rs:75-86`, ADR-0437 §3 |
| A transform layer with a perspective row draws its subtree into an image-filter group with one `Projective` pass: supersampled by the plane's largest scale up to `MAX_SUPERSAMPLE`, its input cut at `W_MIN`, nothing for an edge-on plane | `painter/projective.rs:31,120-178`, `filters/resample/homography.rs:19` |
| `ImageFilter::Transform` takes an `ImageTransform`, an invertible 2D affine map by type | `crates/flui-painting/src/paint/effects.rs:686-691,948-962` |
| A canvas save layer is a lexical scope, `save_layer` to the matching `restore`, with `alpha`, `opacity` and `blend` forms and no image-filter form; the engine already lowers an image filter as a save layer | `crates/flui-painting/src/canvas/state.rs:132-176`, `crates/flui-engine/src/layers/dispatcher/state_stack.rs:385-410` |

A custom painter that wants a flip card or a perspective chart has no way to draw under a camera:
its commands under the camera matrix draw nothing.

The question: how does a painter draw under a perspective, and what happens to a perspective row
in a command's own matrix?

## Decision drivers

- **The extent of a perspective is lexical:** it opens and closes where the painter says, so a
  save layer, a clip, a colour fill and an identity draw inside it mean what they mean anywhere.
- **The same pixels as a perspective layer:** one mechanism, ADR-0437 §2's, with its supersample,
  its cut and its edge-on rule.
- **A refusal is observable:** a perspective row where none is drawn is counted, not only traced.
- **Commands under affine matrices pay nothing.**

## Considered options

1. Keep ADR-0437 §3 as it is.
2. Native perspective in every 2D pipeline (ADR-0437, option 2).
3. Infer a group from runs of commands that share a perspective matrix.
4. A projection image filter: a save layer whose content composites through the projective pass.

## Decision

Chosen option: 4, because a save layer is already the lexical scope that nests with clips and
other layers, and the projective pass is already an image-filter pass, so the painter gets the
layer's pixels without a second way to open a group. Option 3 infers the extent from equal
matrices, which a save layer, a colour fill or a clip in the run makes ambiguous, and keeps the
open group beside the dispatcher's installed matrix as a second record.

### §1. `ImageFilter::Projection`

`flui-painting` gains `ImageFilter::Projection { plane: PlaneProjection, sampling: ImageSampling }`
and `Canvas::save_layer_image_filter(bounds, filter)`, beside `save_layer_alpha` and
`save_layer_blend`, recorded as the save-layer op with the filter; it takes any `ImageFilter`, so a
painter gets a blur scope with it.
`PlaneProjection::try_new(Matrix4) -> Result<PlaneProjection, InvalidPlaneProjection>` takes a
matrix with finite coefficients whose plane map (`PlaneMap::of`) is invertible, projective or
affine. A painter writes:

```rust
canvas.save_layer_image_filter(bounds, ImageFilter::Projection {
    plane: PlaneProjection::try_new(camera * turn)?,
    sampling: ImageSampling::Linear,
});
// draws in the plane's local space, under the canvas's current affine transform
canvas.restore();
```

The scope's content draws in the plane's local space; everything a save layer does inside it
(clips of every op, colour fills over the layer's clip, nested layers, identity draws) is as in
any save layer (ADR-0099).

### §2. The lowering

The dispatcher lowers `ImageFilter::Projection` to `FramePainter::open_projection`
(`painter/projective.rs:120`), the path a perspective transform layer takes: the same group, the
same supersample, the same `W_MIN` cut and the same edge-on rule (nothing drawn, nothing failed).
Its bounds are the save layer's bounds when given, else the clip, as ADR-0099 §1 sets a region. An
affine plane lowers to the `Transform` resample, which changes no bit (ADR-0437 §2).

### §3. A command's own perspective row

A canvas command whose matrix has a perspective row still draws nothing (ADR-0437 §3), and the
frame records it in `RasterCounters::perspective_commands_dropped` beside the `debug` trace. The
documentation of `Canvas::transform` and `set_transform` names the projection scope as the way to
draw under a perspective.

### Consequences

- Good, because a painter draws under a camera with a layer's pixels, and the scope nests like
  every other save layer.
- Good, because the dispatcher's installed-matrix path and every command under an affine matrix
  are unchanged.
- Bad, because a painter that sets a camera through `Canvas::transform` still draws nothing; it
  is now counted and documented, not silent.
- Bad, because every scope is an offscreen and a pass, as a perspective layer is (ADR-0437).

### Confirmation

- `tests::projective_layer_readback`: a rect, a path, a line of text and an image drawn inside a
  projection scope with a camera over a 55° turn about Y read back equal to the same content under
  a `Transform3d` layer with that matrix.
- A scope holding a nested save layer with `BlendMode::Multiply`, a difference clip and a
  `draw_color` reads back as the same content under the layer; an edge-on plane records nothing
  and fails nothing.
- `PlaneProjection::try_new` refuses a non-finite matrix and a singular plane map (a table test in
  `flui-painting`).
- `a_canvas_transform_with_a_perspective_row_drops_only_its_draws` also asserts
  `perspective_commands_dropped` equals the commands dropped.
- A frame of 1 000 commands under affine matrices records the same `DrawItem`s before and after
  (the dispatcher's path is untouched).

## Pros and cons of the options

### 1. Keep §3

- Good, because it costs nothing.
- Bad, because a painter has no way to draw under a camera, and the drop is silent.

### 2. Native perspective

- Good, because it needs no offscreen.
- Bad, because every pipeline's analytic coverage, clip and glyph route assumes an affine map
  (ADR-0437, option 2).

### 3. Runs of a perspective matrix

- Good, because a painter's `Canvas::transform` with a camera would draw without new API.
- Bad, because the run's extent depends on every save layer, clip, colour fill and identity draw
  between the commands, a save layer opened in a run closes out of order with the group, and the
  open group is a second record beside the installed matrix.

### 4. A projection image filter

- Good, because the scope is a save layer: lexical, nested, and lowered by the existing path.
- Bad, because the painter changes its code from `transform` to a scope.

## More information

- Web canvas `setTransform` takes a 2D matrix (`DOMMatrix2DInit`); Core Graphics concatenates an
  affine `CGAffineTransform`; Direct2D draws perspective through its 3D perspective transform
  effect on an image. These keep the canvas matrix affine and put perspective on an effect or a
  layer, as this record does (from their public API documentation, not read for this record at a
  pinned version).
