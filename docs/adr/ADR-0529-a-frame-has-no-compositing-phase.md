# ADR-0529: A frame has no compositing phase, and no node answers whether it needs compositing

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0046](ADR-0046-render-update-impact-contract.md) §1 and §3 only, for the
  compositing-bits impact and the mark that applies it;
  [ADR-0399](ADR-0399-a-frame-phase-borrows-the-pipeline-owner-it-runs-on.md) §1 only, for the
  `Compositing` pass between layout and paint
- **Related:** [ADR-0062](ADR-0062-the-paint-queue-is-the-cross-pass-record.md) (what a paint mark
  is, the one thing the phase could produce);
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (effects are
  stated by `paint_effects`);
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  (the table of hooks, one shorter)
- **Sources:** `flutter/flutter@3.50.1` `packages/flutter/lib/src/rendering/object.dart:537`
  (the `needsCompositing` argument of `pushClipRect`), `:1240` (`flushCompositingBits`), `:3245`
  (`needsCompositing`), `:3250` (`_updateCompositingBits`)

## Context and problem statement

A frame ran four phases on the pipeline owner: layout, compositing, paint and semantics. The second
one walked every subtree whose children or whose `always_needs_compositing` answer had changed and
wrote one bit on each node: whether the node or anything below it has a layer of its own.

In Flutter that bit has a reader. `PaintingContext.pushClipRect`, `pushClipRRect`, `pushClipPath`,
`pushTransform` and their callers take `needsCompositing`: with a layer below, the clip or the
transform must be a layer too, and without one it is cheaper as a canvas save. FLUI copied the bit and
not the question. A render object states its clip, transform and opacity in `paint_effects`, the
recording keeps each as an effect around the content below it, and the engine decides at the replay
what takes a target. Nothing in `crates/` or `packages/` read `RenderNode::needs_compositing` outside
the walk that wrote it.

The walk had one other product: a node whose bit changed was marked for paint. The mark was never the
only one. An impact with `COMPOSITING_BITS` carried the paint bit already, and a node that gained or
lost a child is marked for layout, which repaints it.

The cost was the phase itself: a queue, two flags on every node, a hook 14 render objects overrode, an
update impact, a pass type, a profiler phase, a panic rule of its own, and a mark that climbed the
tree for each inserted or removed child. The question: what does the phase owe the frame?

## Decision drivers

- Code that no production path reads is a rule a reader has to learn for nothing.
- One owner for each decision: which effect takes a target is the engine's.
- No frame changes what it draws.

## Considered options

1. Keep the phase.
2. Give the bit a reader: let paint choose between a layer and a canvas save, as Flutter does.
3. Delete the phase, and let a render object say `PAINT`.

## Decision

Chosen option: 3, because the bit has no reader and its one effect is a mark its callers already make.

- `FramePass<Layout>::into_paint` hands the borrow to paint. A frame is layout, paint and semantics.
- `RenderObject`, `RenderBox` and `RenderSliver` have no `always_needs_compositing`, and a node has
  no compositing flag.
- `RenderUpdateImpact` is `LAYOUT`, `PAINT`, `SEMANTICS` and `COMPOSITED_LAYER_UPDATE`. A setter that
  adds or removes a layer returns `PAINT`. One that only changes a value of a layer that stays returns
  `COMPOSITED_LAYER_UPDATE`, which is about the layers a node pushes and not about the deleted bit.
- `RenderOpacity` pushes a layer at an alpha between 0 and 1 and only there, in a box and a sliver tree;
  the switch that forced one at either end is gone, and so is `RenderTransform`'s, which nothing read.
- `flui_devtools::Phase` has no `Compositing`, since no span carries that name.

### Consequences

- Good, because an inserted or removed child asks for layout and semantics, and for no third climb
  and no third queue entry.
- Good, because an unwound frame has one phase less to settle.
- Bad, because a render object written outside this repository that returned `COMPOSITING_BITS` or
  overrode the hook stops compiling; the change is `PAINT`, or deleting the override.
- Neutral, because an animation that wants a stable layer at its ends has no switch for it. The ends
  repaint once each, as they did for every production widget.

### Confirmation

- The compiler: the hook, the constant and the pass do not exist, so an override or a use is an error.
  `crates/flui-rendering/tests/compile_pass/pipeline_phases.rs` holds the order of a frame.
- `harness_static_opacity_changes_report_their_exact_impact` (`flui-objects`) states the impact of
  every kind of alpha change on both protocols, and `harness_opacity_paints_with_alpha_layer` and its
  sliver twin state which alphas push a layer, after each update.
- `a_retained_scene_is_a_fresh_one_after_random_edits` (`flui-rendering`) compares a retained frame
  with a full repaint over random edits of the tree, the case a missing paint mark would break.

## Pros and cons of the options

### 1. Keep the phase

- Good, because nothing changes.
- Bad, because each new object that pushes a layer has to override a hook whose answer nobody asks
  for, and each review has to check that it did.

### 2. Give the bit a reader

- Good, because a clip or a transform around plain content could be recorded without a layer.
- Bad, because that is the engine's decision here and it has better evidence at the replay: a rounded
  clip that holds a whole draw costs nothing, and one that cuts it is a shape in the shader (ADR-0489).
- Bad, because a second place that decides it can disagree with the first.

### 3. Delete it

- Good, because the frame is shorter and each effect is stated once, in `paint_effects`.
- Bad, because a later design that needs a bottom-up answer about layers builds it anew. It would be
  built for its reader.

## More information

Revisit when something in the record needs to know, before paint, whether a subtree holds a layer.
