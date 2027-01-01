# ADR-0465: A canvas op recorded under a perspective row is refused at recording, and perspective is drawn by a transform layer

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-16
- **Revised:** 2027-01-01: Confirmation names `crates/flui-painting/tests/perspective_refusal.rs` directly.
- **Supersedes:** [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  §3 (the engine collapses a command's perspective row), which this record moves to the recording
  seam; [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  §4 for the count's type and accessor only (`NonFiniteOps` and `DisplayList::non_finite` become
  `RefusedOps` and `DisplayList::refused`); ADR-0306 §4's refusal by kind stands and this record
  extends it.
- **Related:** [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  §2 (a transform layer with a perspective row: the one way perspective is drawn)

## Context and problem statement

Before this record:

| Fact | Evidence |
|---|---|
| `Canvas::transform` and `set_transform` take any `Matrix4` | `crates/flui-painting/src/canvas/transform.rs` |
| Recording refuses an op under a non-finite transform or with non-finite geometry by its kind (a draw is omitted, a clip becomes an empty clip, a save layer loses its bounds, a scope marker is kept) and counts each refusal by reason | `crates/flui-painting/src/display_list/finite.rs`, ADR-0306 §4 |
| The engine collapsed a command whose matrix has a perspective row: it and its neighbours under that matrix drew nothing, with a `debug` trace and no count | `FramePainter::transform` in `crates/flui-engine/src/painter/projective.rs`, ADR-0437 §3 |
| The test for a perspective row was `PlaneMap::of`, private to `flui-engine` | `crates/flui-engine/src/record/plane_map.rs` |
| A `Transform3d` layer with a perspective row draws its subtree projected | ADR-0437 §2, `FramePainter::open_transform_layer` |

So a painter's camera matrix was dropped in the engine, after every consumer of the display list
(damage, bounds, culling, the recording cache) had read the op as if it drew under an affine map,
and nothing counted the drop.

The question: what does a canvas do with an op under a perspective row?

## Decision drivers

- **One rule at the seam:** the display list never holds an op the engine will not draw, so its
  bounds and damage never describe pixels that will not appear.
- **A refusal is counted,** as ADR-0306 §4 counts a non-finite one.
- **One way to draw under a perspective:** the transform layer of ADR-0437 §2.
- **No new op or filter kind** that every consumer of the display list and of `ImageFilter` must
  learn.

## Considered options

1. Keep the engine's collapse (ADR-0437 §3).
2. Refuse at recording, by ADR-0306 §4's rule, and draw perspective with a transform layer.
3. A projection image filter on a canvas save layer.
4. Groups inferred from runs of commands under one perspective matrix.

## Decision

Chosen option: 2, because it moves the drop to the seam where every op is already checked and
counted, so no consumer reads a perspective op, and it adds no API but the count. Option 3 adds a
variant to the `ImageFilter` enum that the damage closure, the display-list bounds and every other
consumer match (`crates/flui-layer/src/damage/closure.rs`), a canvas save-layer op with a filter
slot, and a restore that must know whether its scope opened a group; option 4 infers a scope from
matrix equality, which a save layer, a colour fill or a clip inside the run makes ambiguous.

### §1. The test moves down

`flui_foundation::geometry::Matrix4::has_perspective_row(&self) -> bool` answers whether a finite
matrix's `w` row is not `(0, 0, ·, c)` with `c > 0` (`m[3] != 0 || m[7] != 0 || m[15] <= 0`),
exactly, with no tolerance: a residue of `1e-17` left by `camera * camera.inverse()` is a
perspective row, and the z column and z row (`m[11]` among them) and a positive `m[15]` other than
1 are not. A matrix with a value that is not finite answers `false`. `PlaneMap::of` calls it. The
copies with a tolerance that bound a layer (`display_list/command_ops.rs`,
`flui-layer/src/damage/closure.rs`, `flui-engine/src/painter/layer.rs`) answer another question
and stay.

### §2. The canvas refuses

```rust
// flui_painting::display_list::finite
pub(crate) enum TransformRefusal { NonFinite, Perspective }
impl TransformRefusal { pub(crate) fn of(matrix: &Matrix4) -> Option<Self>; }
pub(crate) enum RefusalReason { Transform, Geometry, Perspective }
pub(crate) enum Replacement { Omitted, Replaced(DrawOp), Marker(DrawOp) }
pub(crate) fn replacement(op: DrawOp, reason: RefusalReason) -> Replacement;

#[non_exhaustive]
pub struct RefusedOps {
    pub transform: usize,     // under a transform with a non-finite element
    pub geometry: usize,      // holding a non-finite value
    pub perspective: usize,   // under a finite transform with a perspective row
    pub dropped_mask_filters: usize, // kept whole, drawn without their mask filter (ADR-0455 §2)
}
impl RefusedOps { pub const fn is_empty(&self) -> bool; pub const fn non_finite(&self) -> usize; }
impl DisplayList { pub fn refused(&self) -> RefusedOps; }
```

The canvas keeps one field, `transform_refusal: Option<TransformRefusal>`, in place of a finiteness
flag: `TransformRefusal::of(&transform)`, set by every operation that sets the transform (`translate`,
`scale`, `rotate`, `skew`, `transform`, `set_transform`), saved and restored with the transform by
`save`, `save_layer` and `restore`, and cleared by `take_recording` and `reset`. A non-finite
matrix stays non-finite under any later factor; a perspective row can leave (a factor that cancels
it), so it is read from each product, never carried. The list checks the transform before the
op's values, so an op under a refused transform counts under the transform's reason whatever it
holds, and a draw a painter refuses before building its op (`refuse_non_finite_draw`, used by the
box decoration) counts the same way.

An op under a perspective row is refused by `finite::replacement`, by its kind, and counted under
`perspective`:

| Op | Under a perspective row |
|---|---|
| a draw (every painting variant, `Color` and `Paint` included) | omitted: a colour fill reads no matrix, yet the canvas is under a camera, which only a layer draws |
| a clip, of either `ClipOp` | an intersection with an empty rectangle keeping its clip behaviour: what follows draws nothing until its scope's restore |
| `SaveLayer` | unbounded, with a transparent `SrcOver` paint in place of its own: its restore changes no pixel whatever its blend mode, colour filter or content, and its `RestoreLayer` stays paired |
| `Save`, `Restore`, `RestoreLayer` | kept, uncounted |

Every replacement and marker is recorded under the identity, so no command of a list holds a
perspective row and no consumer reads the camera. `RefusedOps::non_finite` counts only the first
two reasons: a 3D surface whose picture refused an op under a perspective row stays finite
(`PbrMaterial::is_finite`, `Card3d::is_finite`), while `is_empty`, `append`, `append_isolated` and
`Canvas::record_into` count every refusal. `dropped_mask_filters` counts no refusal: a draw an
engine route cannot blur is recorded whole and draws sharp (ADR-0455 §2), and `is_empty` is false
while it is non-zero. `Canvas::finish` warns once with the four counts.

### §3. The engine

`FramePainter::transform` receives only command matrices without a perspective row: a canvas is
the only recorder of a display list (its `record` is `pub(crate)`, and a list has no
deserializer). A matrix with one there is a recording defect: a `debug_assert!` stops a debug
build, and past it `FramePainter::concat_command` collapses the transform, so the commands under it
draw nothing and the frame records. `Canvas::transform`'s documentation names the `Transform3d` layer as the way to draw under
a camera.

### Consequences

- Good, because damage, bounds and the recording cache never describe an op that draws nothing.
- Good, because the drop is counted where every other refusal is, and no op or filter kind is
  added.
- Bad, because a custom painter still cannot draw under a camera; it uses a `Transform3d` layer
  around it.
- Bad, because a refused save layer has unbounded damage, as a non-finite refusal's has.

### Confirmation

- `crates/flui-painting/tests/perspective_refusal.rs`: `a_canvas_op_under_a_perspective_row_is_refused_by_its_kind` (a
  rect, a path, a clip and a save layer after `transform(camera * turn)` are refused by their
  kinds and counted under `perspective`; after `restore` the next op records; a turn about Y
  without a camera records),
  `every_transform_operation_that_leaves_a_perspective_row_refuses_the_next_op` (`translate`,
  `scale`, `rotate`, `skew` over a camera, `transform` after an affine factor and `set_transform`),
  `a_non_finite_op_under_a_perspective_row_counts_under_perspective`,
  `a_perspective_flag_follows_the_matrix_through_save_restore_and_cancellation`,
  `refused_ops_under_a_perspective_row_are_recorded_under_the_identity`,
  `a_save_layer_under_a_perspective_row_composites_nothing`,
  `a_difference_clip_under_a_perspective_row_hides_what_follows_until_restore`,
  `a_color_fill_under_a_perspective_row_is_refused_by_its_kind`,
  `a_decoration_refused_under_a_perspective_row_counts_one_refusal` and
  `refused_ops_count_a_perspective_refusal_in_every_reader`.
- `has_perspective_row_reads_the_w_row_of_a_finite_matrix` (`flui-foundation`) and
  `record::plane_map::tests::plane_map_and_has_perspective_row_read_the_w_row_over_edge_matrices`
  (`flui-engine`), over `m[15]` 2, 0 and -1, a `1e-17` residue, NaN, `m[11]`, turns without a
  camera and a cancelled camera, each row against its stated answer and the `w` row read off the
  array.
- In `flui-engine`: `tests::projective_layer_readback::a_canvas_transform_with_a_perspective_row_drops_only_its_draws`
  passes through the recording refusal;
  `tests::projective_layer_readback::a_save_layer_under_a_perspective_row_with_a_destructive_blend_leaves_its_clip`
  reads back the pixels under a `Src` layer refused under a camera; and
  `painter::tests::projective::a_command_matrix_with_a_perspective_row_stops_a_debug_build` and
  `painter::tests::projective::a_command_matrix_with_a_perspective_row_draws_nothing_past_the_debug_check`
  hold §3, the second in every profile. That the debug check compiles out of a release build is
  the compiler's `debug_assert!`, which no test of a debug profile reaches.

## Pros and cons of the options

### 1. Engine collapse

- Good, because it exists.
- Bad, because every consumer before the engine reads the op as drawn, and nothing counts it.

### 2. Refusal at recording

- Good, because one seam holds the rule and counts it.
- Bad, because a painter's camera matrix draws nothing, as before.

### 3. A projection filter on a canvas save layer

- Good, because a painter could draw projected.
- Bad, because a new `ImageFilter` variant reaches every consumer of the enum, the save-layer op
  needs a filter slot, its bounds and damage must be projected, and its restore must know whether
  a group opened.

### 4. Runs of a perspective matrix

- Good, because a painter's camera matrix would draw without new API.
- Bad, because the run's extent depends on every op between its commands.
