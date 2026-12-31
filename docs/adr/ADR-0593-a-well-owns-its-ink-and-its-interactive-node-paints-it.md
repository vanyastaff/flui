# ADR-0593: A well owns its ink, and its interactive node paints it

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §1, only the
  clause that the node never takes a colour, a size or a shape: it takes a painter, and reads none of
  them (§2).
- **Related:** [ADR-0028](ADR-0028-design-system-decoupling-contract.md) (the ink substrate it puts below both
  design systems), [ADR-0423](ADR-0423-a-controls-state-colours-are-read-at-paint.md) (the colours the
  ink reads), [ADR-0013](ADR-0013-render-object-attach-self-dirty-handle.md) (how a painter's change
  reaches its render object)
- **Sources:** `flutter/flutter@fd84ba6db81a` (3.50.4, `packages/flutter/lib/src/material/`),
  `flutter/flutter` issues 180157, 86584 and 73315, `androidx/androidx` `androidx-main`
  (`compose/material/material-ripple/.../Ripple.kt`), read 2026-12-29

## Context and problem statement

Material shows a hover, a focus and a press as *ink*: a state layer and waves over a surface. Two
owners are possible. In Flutter it is the surface: an `InkWell` finds the nearest `Material` and
registers a feature there, and `_RenderInkFeatures` paints every feature under its child
(`material.dart:563-636`). In Compose it is the control: an indication node draws around the
control's own content (`Ripple.kt`, `ContentDrawScope.draw`).

FLUI's `InkWell` owns its ink (`crates/flui-material/src/ripple.rs`, `Indication`), which the crate's
`ARCHITECTURE.md` describes and the tracker still counts as a registry owed on `Material`. How it is
painted was not decided and costs:

| Fact, at `f168a10842` | Evidence |
|---|---|
| The `CustomPaint` that waits for ink costs each control one element, one render node, 4 allocations and 721 bytes, of the 3, 2, 47 and 6.1 KB a well adds | `control_over_text` over an empty `CustomPaint` and over an `InkWell` |
| A child that paints its whole box hides its well's ink | `InkWellState::build` gives `CustomPaint` a background painter alone |

Who owns ink, what paints it, and over or under what?

Which of two wells shows a press on the inner one is a question about contacts, not about ink, and is
not decided here.

## Decision drivers

- Ink is clipped, moved, scaled, faded and scrolled as the control it belongs to, with no code that
  says so.
- A control mounts no element and no render node for ink it may never show. The counts of ADR-0322
  only fall.
- A state change paints; it does not lay out.
- The way a widget is written does not change: `InkWell::new().child(..)`.
- What a surface is (fill, shadow, shape, clip) and what a control answers are two concerns, each with
  one owner.

## Considered options

1. The well owns the ink and its interactive node paints it.
2. The well owns the ink and a `CustomPaint` around the child paints it (the code today).
3. The surface owns the ink: a registry on `Material`, as in Flutter.
4. The scene owns the ink: a well states "ink here" and the raster side keeps and orders it.

## Decision

Chosen option: 1. The control is the only place that already has the ink's box, clip, transform,
states and lifetime, and its render object is already there.

### §1 A `Material` knows nothing of ink

`Material` owns its fill, elevation, shadow color, shape and clip, and `InkWell` owns its state layer
and waves. There is no `Material::of`, no controller and no feature type, in the public API or behind
it. A well needs no `Material` above it.

The ink is clipped to `InkWell::shape` in the well's own box. A well that fills a rounded surface
names the surface's shape, as the catalog's controls do; nothing guesses it.

ADR-0028 puts the ink substrate below both design systems. That substrate is the place §2 gives a
control to draw in, which `flui-objects` and `flui-widgets` own and both systems reach. The waves, their
timing and the state layer's alphas are Material's opinion and stay in `flui-material`.

### §2 The interactive node paints the ink

`RenderInteractive` (ADR-0322 §1) gets one more part, a configuration of its own like the others:

```rust
/// What the control draws beside its child.
#[affects(part = paint)]
drawing: Option<Box<Drawing>>,

struct Drawing { painter: PainterPart, order: PaintOrder }
pub enum PaintOrder { UnderChild, OverChild }
```

`InteractiveNode::drawing(painter, order)` sets it, private to the catalogs as the node is. The
order of painting is: the drawing under the child, the child, the drawing over it, the focus ring.

- **`PainterPart` is one painter with what a render object keeps for it**, and `RenderCustomPaint`
  holds two of the same type. It subscribes to `CustomPainter::repaint` through the gated
  `RenderSubscription`, since a painter's listenable is the application's code; it keeps the report
  that the painter's motion tracks rest; and replacing a painter asks the new one `should_repaint`, so
  a rebuild while ink shows paints nothing by itself.
- **It is watched as a part's sources are** (`Mounted`, `Watches`): listened to on attach, silenced on
  detach and on a replacement, and told when tracks settle. An `Rc<dyn CustomPainter>` has no equality,
  so the part writes its `RenderConfig` by hand and states its change by `should_repaint`, not by `==`.
- **The node asks a painter to paint and nothing else.** `CustomPainter::hit_test`, `mouse_cursor` and
  `semantics_regions` are the node's own answers and are not read from it.

The part is absent while the well shows nothing, as the painter is today: a state that becomes visible
rebuilds the well once to attach it, and its rest rebuilds it once to let it go. `InkWell` mounts no
`CustomPaint`. A checkbox, a switch and a radio keep theirs: it draws the control itself, with a size of
its own, under the node.

ADR-0322 §1 says that the node "takes no colour, padding, size, shape or per-state style and never
will". The rule becomes: the node reads none of them. It gives the control one place to draw in, and
what is drawn there, with its colours, shape and states, stays the control's. Without the place, every
control that answers a press with a drawing pays for a second render object.

### §3 A well says whether its ink lies over its child

```rust
InkWell::new().ink_over_child().child(photo)
```

By default the ink lies under the child, so a label keeps its colour at full strength. Over a child
that paints its whole box (a photo, a filled card) `ink_over_child` draws it over. It takes the place
of Flutter's `Ink`, `Ink.image` and the transparent `Material`: the child is any widget, and no
decoration has to move into a surface. What the child holds is covered too: a control inside it lies
under the outer well's state layer.

### Flutter counterparts

| FLUI | Flutter 3.50.4 | Why it differs |
|---|---|---|
| §1 the well owns its ink | `_RenderInkFeatures`, `InkFeature` (`material.dart:563`, `:675`) | A feature is painted by a render object that is not its parent. It applies the transforms between the two (`InkFeature._getPaintTransform`) but not the clips and effects, and it is not told of a move that repaints neither. A maintainer names it as the cause of ink that leaves a scrolled list: "the `Ink` system basically sidesteps our widget hierarchy" (issue 180157, closed into 86584). The documentation tells authors to keep moving transitions out of a `Material` (`material.dart:156`), and says of a surface that changes size: "This can't be avoided" (`ink_well.dart:1486`) |
| §2 the control's node paints it | one `_InkFeatures` per `Material`, and a walk from each feature to the common ancestor and back in every paint | The transform is the one the node is painted under |
| §3 `ink_over_child` | `Ink`, `Ink.image`, `MaterialType.transparency` | "The ink splashes aren't visible!" (`ink_well.dart:277`) is answered by one call on the well |

Compose draws the state layer and the ripple after the content. §3 makes that a choice, since over text
it changes the text's colour.

### Consequences

- Good, because a well falls from 3 elements and 2 render nodes to 2 and 1, by 3 allocations and
  689 bytes, and every button, row, tab and chip with it.
- Good, because ink over a photo is one call, with no surface to add.
- Good, because the surface stays a list of values, and a new control gets ink by mounting a well.
- Bad, because ink cannot leave its well: a wave that spreads from an icon over the bar it stands in, as
  Flutter's unbounded `InkResponse` does, needs a well of that size.
- Bad, because the node that painted a ring alone now paints, listens and draws motion, so a defect in
  that part reaches every control. The part is one type, shared with `RenderCustomPaint`.
- Bad, because every node holds a pointer for the part, ink or not.
- Neutral, because a well still makes its `Indication` when it mounts, with the notifier its painter
  listens to: the handlers of its first press need it. Making it on that press is a smaller change of
  its own.
- Neutral, because a wave marks the nearest repaint boundary, as it does today and in Flutter. Its
  motion runs on the raster side, so a press costs a few paints and not one per frame.

### Confirmation

- `perf_ink_well_over_text`: a well adds 2 elements and 1 render node, and its baseline file falls.
- A case shows a wave painted over an opaque child with `ink_over_child`, and under it without.
- The scenarios of `crates/flui-material/tests/ink_ripple.rs` pass, with the painter read from the node.
- `RenderInteractive`'s rows of the render object harness: a painter's `repaint` marks a paint while it is
  attached and nothing after it is detached or replaced; a painter that answers `false` to
  `should_repaint` replaces another with no paint; tracks that rest are not stated again.
- `RenderCustomPaint`'s rows pass unchanged over the shared part.

## Pros and cons of the options

### 1. The node paints

- Good, because the clip, the transform, the scroll and the hit box are the control's by construction.
- Good, because a control that shows no ink holds a pointer for it, and no element.
- Bad, because the node grows a part.

### 2. A `CustomPaint` around the child

- Good, because it is written, and any painter can go there.
- Good, because the node keeps the narrow rule of ADR-0322 §1.
- Bad, because each control pays an element and a render node for something it shows now and then.

### 3. A registry on `Material`

- Good, because ink can spread past the control, and two controls' waves blend on one surface.
- Bad, because every clip and effect between the surface and the control has to be found and applied
  again, and Flutter does not.
- Bad, because a control with no `Material` above it shows nothing, or fails an assertion.
- Bad, because it costs a render node per surface, and a walk per feature in each paint.

### 4. The scene holds the ink

- Good, because a wave already runs on the raster side with no frame of the tree (`InkMotion`), and a
  scene could drop a wave that ended with no word to the control.
- Bad, because the state layer is a function of states only the control has, so the control keeps a
  record of its ink anyway, and there are two owners to agree.
- Bad, because hits, reduced motion and a lost surface would need a way back from the scene.

## More information

The costs were measured on 2026-12-29 in a debug build with
`flui_testing::control_cost::control_over_text`, which counts and does not time.

The surface half of the tracker's issue is built: `Material::shadow_color`, and the component themes that
feed it. It has no surface tint on purpose (`crates/flui-material/src/material.rs`, "No surface tint").

Revisit §1 when a component of the Material specification needs ink that leaves its control.
