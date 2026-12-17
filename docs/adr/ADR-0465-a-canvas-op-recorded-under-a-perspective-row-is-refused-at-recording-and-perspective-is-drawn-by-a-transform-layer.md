# ADR-0465: A canvas op recorded under a perspective row is refused at recording, and perspective is drawn by a transform layer

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  §4 (an op under a non-finite transform is refused when it is recorded, by its kind, and counted:
  the rule this record extends),
  [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (§2, a transform layer with a perspective row: the one way perspective is drawn; §3, the engine
  collapses a command's perspective row: what this record moves to the recording seam)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| `Canvas::transform` and `set_transform` take any `Matrix4` | `crates/flui-painting/src/canvas/transform.rs:57-70` |
| Recording refuses an op under a non-finite transform or with non-finite geometry by its kind (a draw is omitted, a clip becomes an empty clip, a save layer loses its bounds, a scope marker is kept) and counts each refusal by reason | `crates/flui-painting/src/display_list/finite.rs:1-7,55-110`, ADR-0306 §4 |
| The engine collapses a command whose matrix has a perspective row: it and its neighbours under that matrix draw nothing, with a `debug` trace and no count | `crates/flui-engine/src/painter/projective.rs:75-86`, ADR-0437 §3 |
| The test for a perspective row is `PlaneMap::of`, private to `flui-engine` | `crates/flui-engine/src/record/plane_map.rs:26-60` |
| A `Transform3d` layer with a perspective row draws its subtree projected | ADR-0437 §2, `painter/projective.rs:120-178` |

So a painter's camera matrix is dropped in the engine, after every consumer of the display list
(damage, bounds, culling, the recording cache) has read the op as if it drew under an affine map,
and nothing counts the drop.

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
counted, so no consumer reads a perspective op, and it adds no API. Option 3 adds a variant to the
`ImageFilter` enum that the damage closure, the display-list bounds and every other consumer match
(`crates/flui-layer/src/damage/closure.rs`), a canvas save-layer op with a filter slot, and a
restore that must know whether its scope opened a group; option 4 infers a scope from matrix
equality, which a save layer, a colour fill or a clip inside the run makes ambiguous.

### §1. The test moves down

`flui_foundation::geometry::Matrix4` gains `has_perspective_row(&self) -> bool`: a finite matrix
whose `w` row is not `(0, 0, ·, c)` with `c > 0` (`m[3] != 0 || m[7] != 0 || m[15] <= 0`), the test
`PlaneMap::of` makes today. `PlaneMap::of` calls it.

### §2. The canvas refuses

The canvas keeps, beside `ctm_finite`, whether its transform has a perspective row, updated by
`transform`, `set_transform`, `restore` and the other operations that set `ctm_finite`. An op
recorded under such a transform is refused by `finite::refusal`, by its kind, as an op under a
non-finite transform is, and counted under a third reason: the reason enum `NonFinite` becomes
`Refusal` with `Transform`, `Geometry` and `Perspective`. A clip under a perspective row
becomes an empty clip, as today's engine collapse makes it.

### §3. The engine

`FramePainter::transform` receives only affine plane maps from a canvas. Its projective arm stays
for a display list built otherwise (a deserialized one), with a `debug_assert!` and the collapse.
`Canvas::transform`'s documentation names the `Transform3d` layer as the way to draw under a
camera.

### Consequences

- Good, because damage, bounds and the recording cache never describe an op that draws nothing.
- Good, because the drop is counted where every other refusal is, and no type or op is added.
- Bad, because a custom painter still cannot draw under a camera; it uses a `Transform3d` layer
  around it.

### Confirmation

- A `flui-painting` table test: a rect, a path, a clip and a save layer recorded after
  `transform(camera * turn)` are refused by their kinds and counted under `Perspective`; after
  `restore` the next op records; a turn about Y without a camera (an affine plane map) records.
- `Matrix4::has_perspective_row` table test against `PlaneMap::of` over the matrices of
  `record::plane_map`'s tests.
- `a_canvas_transform_with_a_perspective_row_drops_only_its_draws` keeps passing, now through
  the recording refusal.

## Pros and cons of the options

### 1. Engine collapse

- Good, because it exists.
- Bad, because every consumer before the engine reads the op as drawn, and nothing counts it.

### 2. Refusal at recording

- Good, because one seam holds the rule and counts it.
- Bad, because a painter's camera matrix draws nothing, as today.

### 3. A projection filter on a canvas save layer

- Good, because a painter could draw projected.
- Bad, because a new `ImageFilter` variant reaches every consumer of the enum, the save-layer op
  needs a filter slot, its bounds and damage must be projected, and its restore must know whether
  a group opened.

### 4. Runs of a perspective matrix

- Good, because a painter's camera matrix would draw without new API.
- Bad, because the run's extent depends on every op between its commands.
