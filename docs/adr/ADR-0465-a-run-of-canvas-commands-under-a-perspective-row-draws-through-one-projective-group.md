# ADR-0465: A run of canvas commands under a perspective row draws through one projective group

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (§2, a perspective layer as an image-filter group with a `Projective` pass: kept and reused; §3,
  a command under a perspective row draws nothing: what this record replaces, and the change that
  accepts it adds `Supersedes:` and rewrites §3),
  [ADR-0463](ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md)
  (the dispatcher's one scope stack: the group is one of its scopes)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A canvas command carries its own matrix; the dispatcher installs it on the first command of a run of equal matrices and restores the parent on the next different one | `layers/dispatcher.rs:157-213` (`with_transform`, `flush_active_transform`) |
| A matrix with a perspective row collapses the transform, so the commands of its run draw nothing and a clip among them clips to nothing until its restore | `painter/projective.rs:75-86`, ADR-0437 §3, `docs/gaps.md` "A canvas transform with a perspective row draws nothing" |
| A transform layer with a perspective row draws its subtree into an image-filter group with one `Projective` pass, supersampled up to 2× and bounded by the projected corners | `painter/projective.rs:120-178`, ADR-0437 §2 |
| A clip command freezes at its command's matrix and outlives the run: the flush restores the matrix, not the clip | `dispatcher.rs:150-162`, the comment on `with_transform` |

A custom painter that calls `Canvas::transform` with a camera matrix (a flip card drawn by hand,
a perspective chart) draws nothing, with only a `debug` trace. The same content under a
`Transform3d` layer draws.

The question: how does a canvas command under a perspective row draw?

## Decision drivers

- **The same pixels as a layer:** a command under a camera matrix draws as the same content under
  a `Transform3d` layer with that matrix.
- **One mechanism:** the projective path of ADR-0437 §2, not a second one.
- **A flat run pays nothing:** the dispatcher's cost for affine matrices is unchanged.
- **Clips stay frozen at their command's matrix,** as for affine matrices.

## Considered options

1. Keep the collapse (ADR-0437 §3).
2. Native perspective in every 2D pipeline (ADR-0437 option 2).
3. One projective group per run of commands sharing a perspective matrix.
4. One projective group per command.

## Decision

Chosen option: 3, because it is §2's mechanism at the dispatcher's existing seam, it costs one
offscreen per run rather than per command, and option 2's rewrite of every pipeline is the record
ADR-0437 names for when projected layers show in the frame budget.

### §1. The run opens a group

When `with_transform` installs a matrix that `PlaneMap::of` classifies as `Projective`, the
dispatcher opens what `open_transform_layer` opens for a perspective layer: a save and an
image-filter group whose one pass is the `Projective` resample of the matrix, the subtree drawn
under the parent transform. The group is a scope of the dispatcher's one scope stack (ADR-0463
§5), opened by the first command of the run and closed by `flush_active_transform`, by the next
command whose matrix differs, and by the end of the picture. The commands of the run draw into it
under the parent transform. Its input bounds are the union of the run's command bounds under the
parent transform, cut to the texture-limit square of §2 of ADR-0437.

### §2. A clip under a perspective row

A clip command's shape is outlined (a rect as 4 points, a rounded rect, a superellipse and a path
by their flattened outlines at the device tolerance), its points mapped through the matrix and cut
at `w > 0`, as ADR-0437's bounds are, and the result applied as a path clip in device space under
the parent transform. A clip command closes the open group before it applies, so the clip
outlives the run as an affine one does, and the next drawing command opens a new group. A clip
whose cut leaves nothing clips to nothing, as a clip to an empty rect does.

### §3. What goes

`collapse()` in `FramePainter::transform` and its `debug` trace go: `FramePainter::transform`
takes only affine plane maps, and the dispatcher never hands it a projective one. The duplicate
projectivity test in `painter/layer.rs:38-41` goes; `PlaneMap::of` is the one test.

### Consequences

- Good, because a camera matrix in a custom painter draws, with the per-fragment exactness of
  ADR-0437.
- Good, because a run of commands under one matrix costs one offscreen and one pass, and affine
  runs are unchanged.
- Bad, because a painter that alternates a perspective draw and a clip pays one group per draw
  between clips.
- Bad, because the run's content is resampled bilinearly, as a perspective layer's is (ADR-0437
  Consequences).

### Confirmation

- `tests::projective_layer_readback`: a rect, a path, a line of text and an image drawn by
  `Canvas::transform` with a camera over a 55° turn about Y read back within 1 level of the same
  content under a `Transform3d` layer with that matrix.
- A painter test: three commands sharing a perspective matrix record one `DrawItem::Filter` with
  one `ImageFilterPass::Projective`; a clip between them records two.
- A clip under the camera matrix bounds a later affine draw to the projected outline within 1 px.
- `a_canvas_transform_with_a_perspective_row_drops_only_its_draws` is rewritten to the rule of §1;
  the change says why its expectation no longer holds.
- `rg "fn collapse"` over `crates/flui-engine/src/painter/` finds nothing, and the gaps entry closes.

## Pros and cons of the options

### 1. Collapse

- Good, because it costs nothing.
- Bad, because the commands draw nothing, and the same content under a layer draws.

### 2. Native perspective

- Good, because it needs no offscreen and stays sharp at any magnification.
- Bad, because every pipeline's analytic coverage, clip and glyph route assumes an affine map
  (ADR-0437, its option 2).

### 3. One group per run

- Good, because it reuses §2 of ADR-0437 at the seam where the matrix is installed.
- Bad, because a clip ends the run.

### 4. One group per command

- Good, because it needs no run.
- Bad, because a painter drawing many commands under one matrix pays an offscreen for each.
