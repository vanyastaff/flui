# ADR-0539: A clip hides what lies more than a unit past it, whatever map stands above

- **Status:** Implemented (2026-12-25)
- **Date:** 2026-12-25
- **Supersedes:** [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  §3 for the width of a clip's edge only (its three bullets, the paragraph after them, the row of a
  transform that shrinks more), with the field `edge` of `ChildReport` in §4 and the Consequences bullet on a
  scale below 1; [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8 for its paint only, with the target, the rows and the Confirmation line that name it
- **Related:** [ADR-0517](ADR-0517-a-stored-bound-holds-under-any-upright-scale-above-its-node-and-a-blurs-reach-is-kept-beside-it.md)
  (what a node stores of the same pixel, and why a reader of it may not under-report),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) §6 (a blurred node's
  reach is its ink grown by a margin this edge enters),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation),
  [ADR-0441](ADR-0441-a-viewport-is-a-repaint-boundary.md) (a viewport is a repaint boundary)
- **Revised:** 2026-12-26: a blur is drawn as stated under every map (ADR-0447 §5), so Consequences leaves the
  wider kernel to a shadow and a morphology
- **Sources:** `flutter/flutter@493b58a7` (3.50.3)
  `packages/flutter/lib/src/rendering/sliver_multi_box_adaptor.dart:737-742`;
  `chromium/chromium@d3196b84`
  `third_party/blink/renderer/platform/graphics/paint/cull_rect.cc:72-105` and
  `third_party/blink/common/features.cc:612-620`

## Context and problem statement

A paint leaves out of a content the children its clips hide (ADR-0490 §3). A clip shows a little more
than its rect: the renderer draws an antialiased edge, so a pixel the edge crosses can hold ink that
starts past the rect. ADR-0490 took that distance for one device pixel, in the units of the content where
the clip stands, and never less than one of them. How wide a device pixel is there depends on every map
between the clip and the window, and a paint knows only some:

| The map that shrinks to a quarter stands | What the walk knew | Children in the content, of five, where the unmapped clip leaves two and the third starts 3 units past it |
|---|---|---|
| In the content, recorded by a paint around the clip | How far it shrinks | Three |
| In the content, as the effect of a render object, which a composited-layer update replaces without a paint | Nothing, so no clip bounded anything | Five |
| Above the content, across a repaint boundary | Not that it is there | Two |

One picture had three answers, and the third was recorded as a defect: the pixel at the clip's edge lacks
what the third child gives it. ADR-0425 §8 decided to carry the factor across boundaries and was not built,
because a factor that widens repaints every boundary below it.

How far past its rect does a clip keep a child?

## Decision drivers

- The children in a content are a function of the tree. A frame painted in part, a frame painted whole
  and a first frame hold the same ones (ADR-0406).
- A repaint boundary is a choice of cost. Where one is put changes no pixel.
- A map above a clip changes on every frame of a zoom or of a page transition, most often by an update
  that paints nothing. No paint is owed for it.
- A pixel owes nothing to ink that lies outside a clip as both were authored.
- At a scale of 1 or more, where most windows are, a child that scrolls into a clip comes in as the
  renderer draws it, without a step.
- What a clip hides costs no paint, whatever stands above it.

## Considered options

1. One unit of the content, the same everywhere.
2. A device pixel as far as the content can tell (ADR-0490 §3).
3. A device pixel, from a factor each boundary keeps of its slot (ADR-0425 §8).
4. Nothing: the rect itself, as Flutter's slivers decide.
5. A distance so large that no scale in use reaches past it, or one taken from the least scale known at
   the paint, as Chromium's cull rects.

## Decision

Option 1. A clip shows its rect grown by one unit on each side:

```rust
// crates/flui-rendering/src/pipeline/owner/paint/reach.rs
const EDGE: f64 = 1.0;
```

- **It is read from no map:** not the pixel ratio, not a transform a paint records, not one that is an
  effect. `ReachCache` keeps no width beside a reach, and a reach learned under one map holds under every
  other.
- **Nothing is lost where a unit is a device pixel or more.** Two points of one device pixel lie then
  at most a unit apart along each axis, unless a turn sets the pixel on its corner. A window with a ratio of
  1 or more holds the content it held where no map shrinks, turns or shears and none is an effect of the
  same content.
- **What is lost below that is ink the picture does not have.** A child more than a unit past the rect
  lies outside the clip as both were authored, so a pixel the two share owes it nothing. A renderer that
  resolves the clip and the ink to a coverage each shows some of it all the same: with the pixel's two
  parts at least `1/p` of it apart, where the pixel is `p` units wide, a clip and a glyph that share it
  give at most `(1 − 1/p)² / 4` of the glyph's colour, and a clip fitted to the pixel (ADR-0425 §4) less
  than half of it. Leaving the child out draws the pixel without that error. A line a device pixel wide
  loses more of the same kind of ink (Consequences).
- **The margin of a filter reads the same constant.** A node under a blur of its own reaches as far as its
  ink grown by `ReachStep::margin(EDGE)` (ADR-0447 §6), below an effect transform of the same content too,
  where the reach had no bound before.
- **A kernel the renderer draws wider than stated is the renderer's to correct.** Under a map that scales
  the axes apart the engine draws a shadow, and under one that shears a morphology, with
  a kernel that bounds the stated one. The walk answers by the stated one. A row whose stated halo is a
  unit clear of the clip is left out, and its drawn halo comes into the clip at once when the stated one
  does ([gaps](../gaps.md#the-engines-limits-its-code-does-not-lift-yet)).

What a node stores is another matter. The cull of a partial frame and the damage of a placement read a
bound of what the engine draws (ADR-0517), and one that says less than that leaves a stale pixel. They
read the chain above the node, which both know. A paint decides what the engine is given to draw.

### Consequences

- Good, because the three rows of the table above are one: a repaint boundary put between a map and a
  clip changes nothing in the content.
- Good, because a clip that a content records under an effect transform of its own, which hid nothing with
  ink, hides its children.
- Good, because a zoom, a transition or a change of an ancestor's scale asks for no paint and drops no
  reach that was kept.
- Good, because a type, its composition under a map and a field of each cache slot are one
  constant.
- Bad, because the pixel at the edge of a clip differs from the one a renderer given every child would
  draw, under a scale below 1 and under a turn at a scale of 1. As a child scrolls in there, its part of
  that pixel comes at once where it is a unit away, and not from nothing.
- Bad, because a line the renderer draws a device pixel wide at every scale (ADR-0098 §6) fills, at rest,
  the whole device row that holds its centre, and a clip's edge takes a whole row too (ADR-0425 §4). Such a
  line past the clip by less than half a pixel can stand in the clip's last row in its full colour. It is
  left out, its row with it, where its stated reach is a unit clear of the clip: from 3 units past it for
  a line or a point, whose reach is stated as 2, and from 1 for an outline of no width. The clip cuts the
  line as authored, so the row owes it nothing.
- Bad, because a blurred row under an effect transform that scales the axes apart was kept, and is now left
  out by its stated halo, as one across a repaint boundary was.

### Confirmation

- `a_map_above_a_clip_changes_none_of_the_children_it_hides`: a shrinking, an uneven, an enlarging, a
  turning and a shearing map, in each of the three places of the table;
  `a_clip_hides_what_is_a_unit_past_it_at_every_pixel_ratio`, at 0.5, 1 and 2
  (`crates/flui-rendering/tests/paint_reach.rs`).
- `a_transform_that_shrinks_leaves_out_the_same_clean_child`: a reach learned under one map is read under
  another, with no node of the child painted or measured, and the frame is the first frame of the same tree
  (`crates/flui-rendering/tests/left_out_children.rs`).
- `a_blurred_row_far_from_its_clip_is_left_out`: the margin of a filter, with an effect transform above the
  clip and without (`crates/flui-rendering/tests/filter_reach.rs`).
- `a_reach_is_hidden_by_a_clip_only_when_it_is_bounded_and_clear_of_it` and
  `a_fragment_reaches_as_far_as_the_class_of_its_own_effects_says`: the constant in the cull and in the
  margin (unit tests of `reach.rs`).

## Pros and cons of the options

### 1. One unit of the content

- Good, because it follows from the content alone, so every driver but the last pixel's is met by
  construction.
- Good, because at a scale of 1 or more it is what the walk did.
- Bad, because it gives up agreeing with an uncut drawing inside one pixel below that scale.

### 2. A device pixel as far as the content can tell

- Good, because where every map is recorded in the content, the pixel is what an uncut drawing gives.
- Bad, because the answer changes with where a repaint boundary stands, and a viewport is one
  (ADR-0441), so the common clip was the one that could not tell.
- Bad, because below an effect transform there is no measure, and every child a clip hides is painted.

### 3. A factor each boundary keeps

- Good, because it answers for every map, the ones above a boundary included.
- Bad, because the width at a boundary is then an input of its paint that an ancestor's transform changes:
  the first frame of a page that shrinks repaints every boundary of the page to bring back ink no one
  authored.
- Bad, because a boundary painted alone has to multiply the factors of those above it, and a walk that finds
  a wider one has to mark all below.

### 4. Nothing

- Good, because it is the authored picture at every scale, and there is no constant.
- Bad, because at a scale of 1, where most windows are, glyphs and curves at the edge of a scrolled list
  lose the part of a pixel that a fitted clip shows (ADR-0425 §4), and a child comes in with a step of up to
  half a pixel's colour where the unit fades it in.

Flutter decides so in logical units and without a margin: a sliver paints a child whose interval meets the
extent that is left (`sliver_multi_box_adaptor.dart:737-742`), whatever scales the list.

### 5. A distance no scale reaches past

- Good, because it is a constant too, or nearly.
- Bad, because each clip paints the rows of that distance on both sides of it: Chromium takes 4 000 pixels,
  scaled by the least scale between the layer and the root (`cull_rect.cc:72-105`), to have content
  ready for a scroll the compositor makes without a paint. FLUI keeps a boundary past the clip for that
  (ADR-0490 §6).
- Bad, because a map past the distance is lost again, without a rule that says it is right.

## More information

The gap this record closes was found while ADR-0517's bound was corrected for a turned clip: the stored
bound and the walk's edge had been read as one question.
