# ADR-0478: A render object whose paint panics is left out of its frame, poisoned until it is marked again, and reported as a contained panic

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:**
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (panic containment),
  [ADR-0463](ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md)
  (the engine side: a panic there stays a frame error),
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the raster side's contained panic)

## Context and problem statement

At `origin/main`, the paths below are under `crates/flui-rendering/src/pipeline/owner/`:

| Fact | Evidence |
|---|---|
| One `catch_unwind` per node wraps `paint_raw`, `paint_effects` and `own_effect_layers` | `paint.rs:1005-1011` |
| Its arm restores the recorder (`FragmentRecorder::abandon`: scopes, open canvas, ops truncated to the node's start), discards the payload and returns `Poisoned { phase: Paint }` | `paint.rs:1016-1024`; `crates/flui-rendering/src/context/paint.rs:393` |
| Before the catch the node's flags are consumed; nothing is pushed into the composer until after it | `paint.rs:870-899,982` |
| The error discards the whole frame: the runtime logs it, journals it, calls the embedder's handler and retries with backoff up to 1 s, and the window keeps its last frame | `crates/flui-runtime/src/ui_runtime/frame.rs:240-274`; `construct.rs:455,609-620`; `frame_failure.rs:238` |
| A layer-update panic (`layer_patches_for`) also discards the frame, as `PoisonPhase::LayerUpdate` | `paint.rs`; `crates/flui-rendering/ARCHITECTURE.md` |
| Layout isolates a node: a panic poisons it at once (`Structural`), the walk serves its last committed size, and `mark_needs_layout`, an input change, an insertion or `reassemble` lifts the poison | `poison.rs:35,68-75,267`; `tests/layout_poison.rs` |
| The runtime already reports a panic recovered at a narrower boundary without failing the frame: `FrameFailureKind::RecoveredPanic`, with `PanicText` under the redaction policy | `crates/flui-runtime/src/frame_failure.rs:151-182,398` |
| `flui_foundation::panic::catch` keeps the text; the paint sites catch by hand under `#[expect(clippy::disallowed_methods)]` | `crates/flui-foundation/src/panic.rs:216,240`; `paint.rs:757,1005` |

Flutter 3.50.3 catches a paint exception per object, reports it through
`FlutterError.reportError` and composites the frame without that object's paint
(`packages/flutter/lib/src/rendering/object.dart:3585-3590`).

So one render object whose paint panics on every call stops the whole window. Its retries spin at
the backoff cap, and nothing else on screen moves.

## Decision drivers

- **One broken object does not stop a window.**
- **No spin:** a node that panics is not retried every frame. It is retried when something that
  could change its paint happens.
- **Nothing is lost:** the panic's text reaches the same reports a recovered panic reaches.
- **The frame's state stays consistent:** the recorder, the composer, child order, hit records and
  boundary records.
- **The engine side is unchanged:** a panic there is the engine's defect (ADR-0463 §2).

## Considered options

1. Discard the frame, as today.
2. Leave the node's subtree out of the frame (a hole), poison the node, report the panic.
3. Keep the nearest repaint boundary's last committed content in place of the failed walk.
4. Draw an error marker in the node's bounds.

## Decision

Chosen option: 2.
- **Option 3:** a boundary that covers the window (the root, in most trees) freezes everything
  under it, which hides the failure and stops animations. Its rewind would also have to restore the
  composer's slots, serve marks and update tails on an `Err` that unwinds several levels; the
  hole needs none of that.
- **Option 4:** it adds a drawing policy the framework does not own. It is left to a debug overlay
  of the development agent.
- **Option 1:** it is the failure this record removes.

### §1. The catch

- **The form.** The node's paint, `paint_effects` and `own_effect_layers` run under
  `flui_foundation::panic::catch`, so the text is kept.
- **The recorder.** On a panic the walk calls `FragmentRecorder::abandon`, as today, so the
  recorder is back at the node's start.
- **The walk.** It returns `Ok(Reach::Pinned)` for the node rather than `Err`, so every ancestor
  finishes as on a normal return. The node's children are not placed, and the subtree draws
  nothing this frame.
- **Layer updates.** A panic in `layer_patches_for`'s rebuild poisons the node the same way, and
  the boundary keeps its effect layers as committed. This is the `Ok(None)` arm, which already
  means "stays as committed holds it".

### §2. Poison

- **One table.** `LayoutPoison` becomes `NodePoison`, keyed by `RenderId`, holding a phase per node:
  layout or paint.
- **Poisoning.** A paint panic poisons the node at once, and its dirty marks are not kept for the
  next frame.
- **What is skipped.** A poisoned node is skipped at paint (the hole) and at layer update.
- **What lifts the poison:** `mark_needs_paint` of the node or of a descendant that reaches it, a
  layout of the node, its insertion, its input change, or `reassemble` (a hot reload).
- **Removal.** It goes through the table's `evict`.
- **No timed retry.** A frame does not retry the node on a timer.

### §3. Consistency

- **Child order and hit records.** For a skipped node the parent's child order omits the node's
  children, and `hit_records_revision` is bumped, so input regions, the presented walk and hit
  testing see no node the frame did not draw.
- **Boundaries inside the hole.** A repaint boundary inside the hole is not slotted, and its parent
  retires it as today. It is painted again when the node recovers.
- **Semantics.** They are not derived at paint and are unchanged: the subtree stays accessible.
- **Residue.** The residue scan does not warn for descendants of a poisoned node.

### §4. Reports

- **The report.** Each contained paint panic is reported once per poisoning, through
  `FrameFailureKind::RecoveredPanic` with a source naming the render object's `kind()`, its
  `RenderId` and the phase, and `PanicText` under the runtime's policy.
- **Where it goes.** The report reaches `tracing` at `error`, the development agent's journal, and
  the embedder's `FrameFailureHandler`.
- **The frame.** It is presented, and its outcome counts `paint_panics_contained`.
- **`RenderError::Poisoned { phase: Paint }`.** It stays only for a panic outside a node's catch,
  in the walk itself, which still discards the frame: that is a framework defect.

### Targets

| Target | Bar | Held by |
|---|---|---|
| One node panics in `paint` beside two siblings | the frame is presented, the siblings drawn, the node's subtree absent, one report with its text | `a_paint_panic_leaves_its_subtree_out_and_presents_the_frame` |
| The same node over 60 frames with no new mark | one paint attempt, one report, no frame requested by the poison | `a_poisoned_node_is_not_retried_without_a_mark` |
| `mark_needs_paint` after a fix | the node paints again, no report | `a_mark_lifts_paint_poison` |
| A panic in `paint_effects` and one in a layer update | each contained, the boundary's effect layers kept | `an_effect_panic_is_contained` |
| A pointer over the hole | hits no node of the subtree | `a_hole_is_not_hit` |
| A panic in a node nested three boundaries deep | the recorder and composer balanced; the next frame equals a frame that never painted it | `a_contained_panic_leaves_the_walk_balanced` |

The existing tests that pin the frame discard (`test_run_frame_catches_paint_panic`,
`tests/effect_descriptor_poison.rs`, the harness row at
`flui-objects/tests/render_object_harness.rs:1446`)
are rewritten to the new outcome.

### Consequences

- Good, because a window keeps running with one broken object, and the object's failure is visible
  as a hole and a report.
- Good, because one poison table serves layout and paint.
- Bad, because a frame is presented without part of its content, which Option 1 never did.
- Bad, because a node stuck panicking stays absent until something marks it.

### Confirmation

The targets' tests in `flui-rendering`, a scenario in `flui-testing` that mounts a panicking
painter beside a counter and keeps the counter animating, and the rule of `ARCHITECTURE.md`
("Isolation is deliberately strict") rewritten in the change that builds this.

## Pros and cons of the options

### 1. Discard the frame

- Good, because no partial frame is ever shown.
- Bad, because one object stops the window and its retry spins.

### 2. A hole, poison, report

- Good, because the rest of the window lives, with no spin and no lost text.
- Bad, because part of the content is missing until the node is marked again.

### 3. The boundary's last content

- Good, because no hole is seen.
- Bad, because a large boundary freezes, and the rewind is deep.

### 4. An error marker

- Good, because the failure is visible in place.
- Bad, because it is a drawing policy in the framework, better owned by a debug overlay.
