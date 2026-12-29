# ADR-0593: A well owns its ink, and its interactive node paints it

- **Status:** Proposed (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §1 and §3 (the
  node this gives one more part, and the `Pressed` state §4 narrows),
  [ADR-0423](ADR-0423-a-controls-state-colours-are-read-at-paint.md) (the colours the ink reads),
  [ADR-0013](ADR-0013-render-object-attach-self-dirty-handle.md) (how a painter's change reaches its
  render object)
- **Sources:** `flutter/flutter@fd84ba6db81a` (3.50.4, `packages/flutter/lib/src/material/`),
  `flutter/flutter` issues 180157, 86584 and 73315, `androidx/androidx` `androidx-main`
  (`compose/material/material-ripple/.../Ripple.kt`), read 2026-12-29

## Context and problem statement

Material shows a hover, a focus and a press as *ink*: a state layer and waves over a surface. Two
owners are possible. In Flutter it is the surface: an `InkWell` finds the nearest `Material` and
registers a feature there, and `_RenderInkFeatures` paints every feature under its child
(`material.dart:563-636`). In Compose it is the control: an indication node draws around the
control's own content (`Ripple.kt`, `ContentDrawScope.draw`).

FLUI's `InkWell` owns its ink (`crates/flui-material/src/ripple.rs`, `Indication`; the crate's
`ARCHITECTURE.md` says so), but the tracker still names the missing registry as owed, and three things
follow from no
decision:

| Fact, at `f168a10842` | Evidence |
|---|---|
| The ink costs each control one element, one render node, 4 allocations and 721 bytes at rest, of the 3, 2, 47 and 6.1 KB a well adds | `control_over_text` over an empty `CustomPaint` and over an `InkWell` |
| A press on a well inside a well grows a wave in both | a well of 40 by 20 in one of 100 by 40, pressed in the middle: two waves |
| A child that paints its whole box hides its well's ink | `InkWellState::build` gives `CustomPaint` a background painter alone |

Who owns ink, what paints it, over or under what, and which of several wells under one contact shows
it?

## Decision drivers

- Ink is clipped, moved, scaled, faded and scrolled as the control it belongs to, with no code that
  says so.
- A control at rest pays for its behaviours, not for ink it does not show. The counts of ADR-0322
  only fall.
- A state change paints; it does not lay out and does not repaint a surface around the control.
- The way a widget is written does not change: `InkWell::new().child(..)`.
- One contact gives one answer: the control that would run is the one that shows it.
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

### §2 The interactive node paints the ink

`RenderInteractive` (ADR-0322 §1) gets one more part:

```rust
/// What the node paints of the control's own beside its child, and where.
#[affects(paint)]
backdrop: Option<Box<NodePainter>>,

struct NodePainter { painter: Rc<dyn CustomPainter>, order: PaintOrder }
enum PaintOrder { UnderChild, OverChild }
```

`InteractiveNode::painter(painter, order)` sets it, private to the catalogs as the node is. The order
of painting is: the painter under the child, the child, the painter over it, the focus ring. The part
listens to the painter's `repaint` through the node's own invalidation handle while it is attached, and
draws what the painter states in motion as `RenderCustomPaint` does; the two share that code, and the
shared part moves down into one type both hold.

The part is absent while the well is at rest, as the painter is today, so a well at rest holds one
empty pointer for its ink. A state that becomes visible rebuilds the well once to attach it, and its
rest rebuilds it once to let it go.

`InkWell` mounts no `CustomPaint`. A checkbox, a switch and a radio keep theirs: it draws the control
itself, with a size of its own, under the node.

### §3 A well says whether its ink lies over its child

```rust
InkWell::new().ink_over_child().child(photo)
```

By default the ink lies under the child, so a label keeps its colour at full strength. Over a child
that paints its whole box (a photo, a filled card) the ink is drawn over it with `ink_over_child`. It
takes the place of Flutter's `Ink`, `Ink.image` and the transparent `Material`: the child is any
widget, and no decoration has to move into a surface.

### §4 One contact presses one well

A contact belongs to the innermost interactive node on its path that has a handler for a primary press.
That node alone takes `Pressed` (ADR-0322 §3) from the contact, and with it the state layer, the wave
and whatever its style resolves for a press. The nodes around it see a hover, as they did.

The contact holds the answer, not the nodes: `flui-interaction` keeps one record per live contact, and a
node asks it on the way up from the innermost:

```rust
/// Takes this contact's press for the caller. `true` for the first that asks.
pub fn take_press(&self) -> bool   // on PointerDispatch, for a `Down`
```

The record lives as long as its contact, so an up, a cancel or a lost window ends it with no node having
to give it back. A node that is disabled or has no primary handler does not ask. No element publishes
anything to the subtree and a node keeps no list of those inside it.

Which gesture wins stays the arena's answer. Where the innermost well takes no tap, as one with a long
press alone, the tap of the well around it still runs, and shows `Pressed` for the 100 ms an activation
holds it.

### Flutter counterparts

| FLUI | Flutter 3.50.4 | Why it differs |
|---|---|---|
| §1 the well owns its ink | `_RenderInkFeatures`, `InkFeature` (`material.dart:563`, `:675`) | A feature is painted by a render object that is not its parent, so the clips, transforms and effects between the two are not applied. A maintainer names it as the cause of ink that leaves a scrolled list: "the `Ink` system basically sidesteps our widget hierarchy" (issue 180157, closed into 86584). The documentation tells authors to keep moving transitions out of a `Material` (`ink_well.dart`, "Layout change notifications") and says of a surface that changes size: "This can't be avoided" |
| §2 painted by the control's node | one `_InkFeatures` per `Material`, and a walk from each feature to the common ancestor and back in every paint (`InkFeature._getPaintTransform`) | No walk, no second repaint area: the control's own layer is what changes |
| §3 `ink_over_child` | `Ink`, `Ink.image`, `MaterialType.transparency` | The troubleshooting section "The ink splashes aren't visible!" has no case left |
| §4 the contact holds who is pressed | `_ParentInkResponseProvider` around every well, `markChildInkResponsePressed` up the chain (`ink_well.dart:867`, `:1167`) | An inherited element per control is what ADR-0322 removed |

Compose draws the state layer and the ripple after the content. §3 makes that a choice, since over text
it changes the text's colour.

### Consequences

- Good, because a well at rest falls from 3 elements and 2 render nodes to 2 and 1, by about 4
  allocations and 700 bytes, on every button, row, tab, chip and toggle.
- Good, because a button in a row that opens a page no longer lights the row.
- Good, because ink over a photo is one call, with no surface to add.
- Good, because the surface half of the substrate stays a list of values, and a new control gets ink by
  mounting a well.
- Bad, because ink cannot leave its well: a wave that spreads from an icon over the bar it stands in, as
  Flutter's unbounded `InkResponse` does, needs a well of that size.
- Bad, because the node that painted a ring alone now paints, listens and draws motion, so a defect in
  that part reaches every control. The part is one type, shared with `RenderCustomPaint`.
- Bad, because a contact's record gains a field every pointer dispatch can reach, for the catalogs.
- Neutral, because Cupertino's controls and `RawButton` mount the node too and follow §4.

### Confirmation

- `perf_ink_well_over_text`: a well adds 2 elements and 1 render node, and its baseline file falls.
- A scenario presses a well inside a well: one wave, the inner one's; the outer's controller never has
  `Pressed`; and it presses the outer beside the inner: one wave, the outer's.
- A scenario presses the inner while it is disabled: the outer takes the press.
- A readback row shows a wave over an opaque child with `ink_over_child`, and none without it.
- The scenarios of `crates/flui-material/tests/ink_ripple.rs` pass unchanged but for the element they
  read the painter from.
- `RenderInteractive`'s rows of the render object harness: a painter's `repaint` marks a paint while it is
  attached, and nothing after it is detached or replaced.

## Pros and cons of the options

### 1. The node paints

- Good, because the clip, the transform, the scroll and the hit box are the control's by construction.
- Good, because it is the cheapest at rest: a pointer.
- Bad, because the node grows a part.

### 2. A `CustomPaint` around the child

- Good, because it is written, and any painter can go there.
- Bad, because each control pays an element and a render node for something it shows a few times a
  minute.

### 3. A registry on `Material`

- Good, because ink can spread past the control, and two controls' waves blend on one surface.
- Bad, because every effect between the surface and the control (a clip, a scale, an opacity, a scroll)
  has to be found and applied again; Flutter applies the translation and leaves the rest.
- Bad, because a wave repaints the surface that holds a hundred other controls.
- Bad, because a control with no `Material` above it shows nothing, or fails an assertion.
- Bad, because it costs a render node per surface, and each feature a path of allocations per paint.

### 4. The scene holds the ink

- Good, because a wave already runs on the raster side with no frame of the tree (`InkMotion`), and a
  scene could drop a wave that ended with no word to the control.
- Bad, because the state layer is a function of states only the control has, so the control keeps a
  record of its ink anyway, and there are two owners to agree.
- Bad, because hits, reduced motion and a lost surface would need a way back from the scene.

## More information

The first two rows of the context's table were measured on 2026-12-29 in debug, with
`flui_testing::control_cost::control_over_text`, whose counts do not depend on the build's speed.

The surface half of the tracker's issue is built: `Material::shadow_color`, and the component themes that
feed it. It has no surface tint on purpose (`crates/flui-material/src/material.rs`, "No surface tint").

Revisit §1 when a component of the Material specification needs ink that leaves its control.
