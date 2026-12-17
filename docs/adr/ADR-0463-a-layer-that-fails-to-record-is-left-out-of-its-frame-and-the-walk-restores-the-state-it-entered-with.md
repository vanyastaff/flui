# ADR-0463: A layer that fails to record is left out of its frame, and the walk restores the state it entered with

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (`layers` at row 9; its moves M9 and M11 take `compositor.rs`, `offscreen.rs` and
  `image_filter.rs` out of the module: kept),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (a frame's GPU fault and its retry: kept; a layer left out here is not a fault of the frame),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the memory budget: a limit reached is the frame's, not a layer's). The change that builds this
  record removes the first line of `docs/gaps.md`'s "The engine's limits its code does not lift
  yet", which says isolating a layer needs its own ADR, and rewrites `ARCHITECTURE.md:147` ("The
  scopes assume a balanced list").
- **Sources:** the audit of `layers/` at `5afaa8c472`; Skia, Chromium cc and Flutter from knowledge,
  not read for this record

## Context and problem statement

How the scene walk in `crates/flui-engine/src/layers/` handles a layer it cannot record, at
`5afaa8c472`:

| Fact | Evidence |
|---|---|
| A recording error is sticky in the painter's segment: once set, every later `enter` skips its subtree and `record_scene` returns `Err`, so the frame is not presented | `layers/walk.rs:411-417,509-511`, `record/command_ir.rs:348-355,585-590` |
| The errors are a non-finite or unsupported geometry, an image filter or a backdrop the engine refuses, an external texture that is missing, and a resource limit (`Limit`) | `record/command_ir.rs:348-355` |
| Each display list is bracketed by exactly one save and one restore; a list left unbalanced by its producer (a release `Canvas::finish` only warns, `CustomPaint` checks the count only in debug) leaves a painter save or an open compositor layer behind, so later siblings draw shifted or into the wrong layer | `layers/routing.rs:298-302`, `flui-painting/src/canvas.rs:330-342`, `flui-objects/src/proxy/custom_paint.rs:247-257`, `crates/flui-engine/ARCHITECTURE.md:147` |
| An unmatched transform pop restores whatever save is on top, and an unmatched clip pop refuses to; the open state lives in five records (`clip_frames`, `transform_scopes`, `followers`, the painter's state stack, the compositor's layer stack) | `layers/dispatcher/state_stack.rs:135-149,180-187`, `layers/walk.rs:334-390` |
| A panic is caught once, around the whole draw | `executor/draw.rs:71` |

One bad value in one layer (a non-finite transform from an animation, a blur sigma out of range)
blanks the window for as long as the value lasts, and one unbalanced display list corrupts every
sibling drawn after it.

## Decision drivers

- **A layer's input fault stays the layer's:** the rest of the scene draws.
- **The walk's state after a layer is the state before it,** whatever the layer did.
- **One record of open state** that both a failed layer and an unbalanced list unwind to.
- **A fault of the frame stays the frame's:** an exhausted budget or an engine bug is not
  attributed to whichever layer met it.
- **The application learns** which layers were left out, in the frame's report.

## Considered options

1. Keep failing the frame on the first recording error.
2. Sanitize at the point of use: a non-finite value draws nothing and records no error (Chromium
   cc does not draw a node whose transform is not invertible; from knowledge).
3. Leave out the failing layer's subtree, unwind to a mark taken at its entry, and report it.
4. Option 3, and contain a panic per layer as well.

## Decision

Chosen option: 3, because it keeps the error typed and visible, as option 2 does not, and
draws the rest of the frame, as option 1 does not.

### §1. The mark

`layers::walk` takes a `LayerMark` when it enters a node that opens state (a transform, clip,
opacity, filter, offscreen or backdrop layer) and before each display list it dispatches: the
painter's save depth, the compositor's open-layer depth, the length of the open segment's
recorded runs and the dispatcher's scope depths. `LayerDispatcher` owns the one stack of open
scopes, which replaces `clip_frames`, `transform_scopes` and `followers`; a pop without a push
is an engine bug the dispatcher reports with `debug_assert!` and ignores in release, never a
restore of someone else's save.

### §2. A layer that fails

A layer-local error (`Geometry`, `ImageFilter`, `Backdrop`, `External`) raised inside a node's
subtree leaves that node out: the walk skips the rest of the subtree, unwinds to the node's mark
(discards the compositor layers opened since, restores the painter's saves, truncates the
recorded runs), clears the segment's error, and continues with the next sibling. The node's
region is drawn without it; its damage stays as it was, so the next frame that changes the node
records it again.

`Limit` stays the frame's error, as today: the budget is shared, and the layer that meets it is
not the one that filled it. A panic stays the frame's: after an unwind inside the painter its
state is not known, so option 4 would continue a frame from state nobody can vouch for; the frame
fails as ADR-0460 classifies it.

### §3. A display list that leaves state open

`dispatch_commands` unwinds to the mark taken before the list, as Skia restores to the saved
count around a picture's playback (`SkCanvas::drawPicture`): saves the list
left open are restored and compositor layers it left open are closed as drawn. A debug build
also reports the imbalance with the list's owner.

### §4. Report

`RasterCounters::layers_left_out` counts the nodes left out in the frame, and the frame keeps
the first one's `LayerLeftOut { layer: LayerId, reason: LayerFault }`, `LayerFault` a
`flui-foundation` enum of the four layer-local kinds; a `tracing` warning names it once per
layer and kind until the layer records again.

### Consequences

- Good, because a bad value in one layer costs that layer, not the window.
- Good, because an unbalanced display list cannot move or swallow its siblings.
- Good, because the open state has one stack the unwinding reads.
- Bad, because a frame can show a scene with a layer missing, and an application that does not
  read the report sees a hole instead of a blank window.
- Neutral, because a mark is a few integers copied at entry.

### Confirmation

- A scene test through `HeadlessRenderer` per layer-local error kind: a sibling after the
  failing layer draws at its own position, the frame presents, `layers_left_out` is 1 and the
  first fault names the layer.
- A test that a `Limit` error still fails the frame, and that a panic inside a layer still fails
  it with the status ADR-0460 gives.
- A test with a display list that leaves one `Save` and one `SaveLayer` open: the next sibling
  draws untransformed and into the parent layer.
- A test that a pop without a push leaves the painter's save depth unchanged.
- A nesting test at 65 levels: the 65th layer is left out and its ancestors draw.
- `rg` finds no `clip_frames`, `transform_scopes` or `followers` stack beside the dispatcher's.

## Pros and cons of the options

### 1. Fail the frame

- Good, because nothing partial is shown.
- Bad, because one animated value blanks the window for as long as it lasts.

### 2. Sanitize at use

- Good, because nothing is reported and nothing is skipped.
- Bad, because the error is invisible, each sanitizing site is a second rule, and a refused
  filter or a missing external texture has no value to sanitize to.

### 3. Leave the layer out, unwind to its mark

- Good, because the fault stays typed, reported and local.
- Bad, because the walk carries a mark per stateful node.

### 4. Contain panics per layer too

- Good, because an engine bug in one layer would not fail the frame.
- Bad, because the painter's state after an unwind is not known, so the frame would go on from
  state that may be corrupt.

## More information

- Flutter 3.50.1 asserts on a non-finite transform in debug and has no per-layer recovery in its
  layer tree's paint (from knowledge, not read for this record).
- The other findings of the audit of `layers/` (no culling on a full frame, an opacity of zero
  recorded, two conversions of one image filter, allocations on a warm frame, offscreen error
  paths without a guard) are fixes inside accepted decisions, task T34 of engine-capabilities.
