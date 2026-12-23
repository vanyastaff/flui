# ADR-0490: A paint draws the subtrees its clips show and measures the ones they hide

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0411](ADR-0411-a-paint-leaves-out-the-subtrees-its-clips-hide.md) and
  [ADR-0442](ADR-0442-a-paint-leaves-out-a-hidden-repaint-boundary-past-a-cache-extent.md). This
  record states their rule whole, with §4 new: a hidden subtree that owes a paint is no longer
  painted to learn that a clip hides it.
- **Superseded-by:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8 for §3's edge at a content's root and the Consequences bullet on a scale below 1 only
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the scene a paint writes, and the engine walk that skips what damage cannot reach),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8 (the scale above a content, which §3's edge does not know yet),
  [ADR-0441](ADR-0441-a-viewport-is-a-repaint-boundary.md) (a viewport is a repaint boundary),
  [ADR-0478](ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md)
  (a paint that panics; a measure is one)
- **Revised:** 2026-12-23: §4 names the paragraph whose lines no layout holds yet among the ones a measure
  answers a larger box for (ADR-0491 §4)
- **Sources:** `chromium/chromium@d3196b84`
  `third_party/blink/renderer/platform/graphics/paint/cull_rect.cc:49-70` (a cull rect is kept
  until a scroll moves it far enough, and is expanded by twice that distance) and
  `third_party/blink/common/features.cc:612-620` (the expansion: 4 000 px, 2 000 on Android);
  `flutter/flutter@ae9b586f` (3.50.1) `engine/src/flutter/flow/layers/layer.h:218`
  (`Layer::needs_painting`, the cull at raster),
  `packages/flutter/lib/src/rendering/viewport.dart:993-999` (a viewport paints the slivers
  that are visible; `RenderAbstractViewport.defaultCacheExtent` is 250) and
  `packages/flutter/lib/src/rendering/object.dart` (`PaintingContext.paintChild` paints every
  child it is given); `linebender/xilem@e0b66939` `masonry_core/src/passes/paint.rs` (`paint_widget`
  skips a stashed widget alone, over the note "We could skip painting children outside the parent
  clip path")

## Context and problem statement

A repaint boundary that owes a paint walks the render objects under it: each records its fragment,
and the composer appends the fragment's pictures and effects to the boundary's content. A scrolled
column of 3 000 rows is one boundary, and its viewport's clip shows about thirty of them. ADR-0411
leaves a row a clip hides out of the content, and a clean one out of the walk, by the reach its last
paint had. A row that owes a paint has no such reach. It was painted into the content, found
hidden and taken out again.

A row owes a paint on the first frame of a page and whenever it was laid out: a window dragged
wider lays out every row on every frame. On the dashboard scenario (300 cards of wrapped text, 60
widths) each frame collected the glyphs of 300 cards, composed their pictures and dropped 290 of
them.

What does a paint have to do to a hidden subtree that owes one, for the scene to stay a function
of the tree?

## Decision drivers

- A frame's paint costs what its clips show. A hidden subtree costs a lookup while it is clean,
  and while it is not, no glyph list, no picture and no entry of a content.
- The scene is a function of the render tree and the clips. ADR-0406 compares a retained scene with
  its recomputation, so what is left out cannot depend on which paints came before.
- No render object declares ink bounds. A declaration that is too small loses pixels, with no test
  that fails, and a third party's object would have to know to write one.
- What the scene reads besides pixels (a leader, a follower, an annotation) stays in the scene
  whatever the clips are.
- A row about to scroll in shows at once: the rows a lazy list lays out ahead of a scroll have
  their layers in the scene before they show.
- A change inside a subtree that is out of the scene is not lost.
- A paint with no fragment clip above it keeps no reach and seals no run it did not seal before.

## Considered options

1. A child whose box lies outside the clips is measured: the paint of its subtree runs into a
   recorder that keeps the extent of its ink and nothing else.
2. A child is painted into the content and taken out when its reach is hidden (ADR-0411).
3. A cull rect pushed down before paint, as Blink does: each render object is given the visible
   rect in its own space and skips itself.
4. Ink bounds known from layout (Blink's visual overflow, Flutter's `paintBounds`) and tested
   against the clip at paint.
5. The layout box tested against the clip.
6. Every child's chunks stay in the content, and a clean child's chunks are reused without a walk
   of it.
7. A repaint boundary inserted by the framework around each child of a scrolled list, or a lazy
   list in place of the column.
8. Option 2 with a paragraph's glyph list collected when a picture that stayed is first read.
9. Paint containment a widget declares, as CSS has it: `contain: paint` clips what an element draws
   to its box, so the box answers for its ink
   ([CSS Containment 2](https://www.w3.org/TR/css-contain-2/#containment-paint) §3.4), and
   `content-visibility: auto` adds that the contents of an element out of view are skipped (§4.2).

## Decision

Chosen option: 1, because it is the only one that draws nothing for a hidden subtree and still
reads the bound of its ink from the code that would draw it. Option 6 is not rejected: it is
the step for the clean children in view, and it is listed in
[gaps](../gaps.md#a-repaint-walks-every-clean-render-object-that-is-in-view-or-under-no-clip).

### §1 A subtree has a reach

The walk answers a `Reach` (`crates/flui-rendering/src/pipeline/owner/paint/reach.rs`) for every
subtree it paints or measures, in the space of the content it paints into:

```rust
enum Reach {
    Nothing,            // draws nothing
    Within(Rect<f64>),  // every pixel lies in the rect
    Unbounded,          // may draw anywhere its clips allow
    Pinned,             // read by the scene besides its pixels
}
```

A run adds the damage extent of its display list. A recorder lends a painter the canvas of a
`RecordingCanvas` (`flui-painting`), which answers with the list whether it would be the same, moved,
had it been started elsewhere (`Recorded::moves_with_start`). A run whose painter set the canvas
transform outright, read where the canvas or its bounds are, read back its commands or started a
recording of its own adds `Unbounded`, drawn or not: its ink may not move with the node, so no reach is
kept for it. A clip the painter opened around the run still bounds it. No method of the `Canvas` the
painter holds starts a lent recording, so none takes the answer back.

A fragment scope closes over the reach inside it: a rect or rounded-rect clip whose behaviour is not
`Clip::None` leaves of it what the clip shows (§3's edge included), a transform scope or the node's
own transform effect makes a bounded reach `Unbounded`, and a shader mask, a backdrop filter, an
annotated region, a leader, a follower and a mesh surface make it `Pinned`. A child that still owes a
layout and a paint that read its anchor are `Pinned`. A child skipped by `skip_paint` is `Nothing`:
whatever changes the answer marks the node for paint (the contract of `RenderObject::skip_paint`; a
composited-layer update alone does not do, since a parent it does not mark keeps the chunks it
recorded around the child), and the walk asks again. So is a sliver with no paint extent, which becomes
visible only through a layout. A repaint boundary child answers its content's reach
(§6).

### §2 Only a fragment clip narrows what shows

The walk carries a `Cull` (`Open`, `To(Rect)`, `Shut`) down to each child: the part of the content's
own space that shows through every rect and rounded-rect clip scope open around it. Each clip shows
its rect grown by §3's edge where the clip was opened, and a cull is `Shut` where the rects shown
share no area. Inside a transform scope, under a node's own transform effect and inside a pinned
scope a cull that is not `Shut` is `Open` again: no transform shows what no clip leaves room for. A
clip a render object declares as an effect does not narrow it: a
composited-layer update replaces such a clip without a paint, so no paint may depend on it.

The same rule holds for where a parent cuts its runs into chunks, which §3's mark makes depend
on the cull. An update of a node's own effects can bring or take a transform and so open or
close the cull below it, so the paint that serves the update records the chunks below that node
again and keeps none by their place in the previous content.

### §3 A hidden child is never in the content

At a parent with more than one child and a cull that is not `Open`, a child is left out when no part
of it shows. A part is a run, a repaint boundary that was slotted or a scope that is `Pinned`, and a
run shows when its reach shares an area with the cull where the run was drawn.

The parts decide, and not the reach of the whole. The box around two runs on either side of a clip
lies in the clip, and the box a measure answers is wider than the ink (§4), so a child judged by
either would be in the content after one walk and out of it after another. The reach still proves a
child hidden: it is clipped by the rects that narrow the cull, so where the cull hides all of it, it
hides each part. That is what a kept reach is read for.

A clip shows what lies within an `Edge` of its rect: the pixel the renderer's antialiasing covers
around ink, one device pixel, and never under one logical pixel of the content. The walk carries it
down with the cull:

- at a content's root it is a device pixel at the pipeline's pixel ratio, until ADR-0425 §8 gives it
  the scale above the content;
- inside a transform scope a fragment records it is as far as a pixel of it reaches along either axis
  below the transform (`Edge::under`: the larger half of `Matrix4::pixel_reach`, which under a turn is
  up to √2 times what the smaller singular value says), never less than it was, and without a measure
  when the matrix is not affine in the plane or flattens it;
- under a node's own transform effect it is without a measure, since a composited-layer update
  replaces that transform without a paint.

A clip whose edge has no measure bounds nothing. A scale the scene applies above the content is the
one case the walk cannot see (Consequences).

A child's reach is learned in one of three ways, and none changes whether the child stays: it is in
the content exactly when a part of its paint shows. A reach is kept relative to the child's paint
origin as four `f32` rounded outward, which lets a scroll move it without a paint. A reach past
4 000 000 logical pixels from the origin is not kept.

1. A child that owes no paint work (`RenderNode::owes_paint_work`: a layout of the node, a mark
   for paint on it or below it, an update of its own layers) and has a kept reach that the clips
   hide is not walked. One whose kept reach shows is painted.
2. A child that owes a paint, or has no kept reach, and whose layout box the clips hide is
   measured (§4), unless the last walk of it found what only a paint can bound.
3. Any other child is painted into the content. When no part of it showed all the same, the
   composer returns to the mark taken before the child (`FragmentComposer::mark`, `leave_out`,
   `SceneWriter::truncate` in `flui-layer`).

The mark seals the parent's open run before all three, and a child taken out gives back the numbers
its runs and effects had taken in the content (the ordinals entries are paired by between two
frames), so neither what a content holds, where its chunks are cut nor what they are called tells
which way was taken.

A kept reach is a copy of what a paint of the subtree records, and each thing that changes the
recording without a paint mark on the child forgets it:

| What changes | What forgets the reach |
|---|---|
| The child is painted or measured | the walk writes its slot anew, with what it learned or with nothing |
| A composited-layer update of a node | `forget_reaches_over`: the node's and every ancestor's, where the update is admitted, on both ways into the scheduler |
| A layout that fails after it laid out descendants | nothing forgets; the poisoned root commits the paint mark a finished layout commits, and the child owes paint work |
| A transform above the child that now shrinks more | nothing forgets; the slot keeps the edge of its walk, and a wider one does not read it |
| The pixel ratio | `forget_scene`, with every recording |
| A paint pass that fails or unwinds | the pass's scratch is dropped, and every reach with it |

A composited-layer update of a node under a child that is left out has no layer in the content
to patch, and a repaint discards the list of nodes that asked. With the reaches over the node
forgotten, the boundary's repaint walks down to it, the request is spent, and the child is left
out again by the reach that walk returns.

A failed pass drops every reach, not only those of the children it walked: the walk cleared
paint flags and recorded layer requests the commit never applied, and the retry reaches them
only by walking the children again.

### §4 A measure is a paint whose recording keeps only its extent

A measure (`PipelineOwner::look` and `measure_subtree`, `paint/measure.rs`) enters every node and
records its fragment through the functions the paint walk uses (`enter_node`, `record_node` in
`paint/node.rs`), so the same `paint` runs with the same gates, text loans, panic containment and
flags. Two things differ:

- **The canvas measures.** The recorder lends the painter the canvas of a `MeasuringCanvas`
  (`crates/flui-painting/src/canvas/measuring.rs`), which starts a recording with `start_at` and ends
  it with `take() -> Measured`: the extent, whether the recording moves with its start (§1), whether
  the painter drew without reading back a command it had drawn, and the recording itself where a
  caller's value is in it. Text goes through `Canvas::draw_or_measure(outline, draw)`: a measuring
  canvas adds the outline, the ink of the laid-out lines or the box that holds the ink of counted ones
  (`ParagraphLayout::ink`), and never runs
  `draw`, which collects the glyph list; the text a `TextPainter` lays out and each block of a
  `LongTextPainter` go through it alike. The canvas counts what it left unbuilt, so `Canvas::len`,
  `is_empty` and `bounds` answer as a drawing canvas does. Its list alone lacks the texts. A painter that takes
  the list (`display_list`, `take_recording`), empties the canvas (`reset`) or puts another in its
  place could draw by an answer a paint would not give, and so could one that asks for the count or the
  bounds after a text's shadow, which is known to cast nothing only once it is built
  (`Canvas::draw_or_measure_in_doubt`). The measure stops there, whatever clip is open, and the child is
  painted, then and in every later walk, since a paint tells of such a read too
  (`Recorded::drawn_blind`).
- **The operations are replayed into the reach alone** (`FragmentReach`, which the paint walk
  shares): no run, layer or slot goes to the composer.

What a painter reads from a lent canvas holds for that call. One that keeps an answer for a later
paint (`paint` takes `&self`, so it would be in a cell of the node) draws by a list its text is
missing from, in view too: `PaintContext::canvas` states the contract, and no type holds it.

A panic in a measure is the node's, as one in a paint is (ADR-0478): it is caught once, reported,
and the node's box is filled where the child is painted after all. The exception is a painter that read
its commands back, as above, since what it panicked at may be the missing text. Nothing is reported or
poisoned for it, and the paint that follows calls it again: a panic there is the node's, and it is
the second one that is reported. A node its last paint poisoned is painted too then, though the
measure spent the mark that lets it be tried again, and one that is measured without a panic leaves
the table of the poisoned. On the Web a panic aborts, so a painter that takes a text's command for
granted in the list it reads back (`expect` on the last one) ends the application when its row is
hidden, and not while it shows.

The walk has the pipeline borrowed, and two values a fragment carries can run a caller's code when
they drop: an annotation's value, and a recording that holds a paragraph (the font bytes may be the
caller's) or a scene (`DisplayList::holds_callers_value`, a `match` without a wildcard, so a new
`DrawOp` does not compile until it is told which it is). Every such value a walk gives up goes to
the scene's owner (`SceneWriter::discard`): what a measure read, what a painter recorded before it
panicked, a paint that is taken out again (`SceneWriter::truncate`), its last run still open included,
the contents of a boundary that is taken back (§6), and a run in whose place the previous chunk is
kept, where the two hold different paragraphs. They drop with what the frame releases, once the
pipeline is free, as the values of a content the scene replaced do, and a destructor that panics
there panics out of that release, once every other content has been let go of
(`ReleasedContents::reclaim`). A boundary that is served alone and retired by the same pass leaves its
content in the patch alone, and `SceneOwner::apply` hands it back the same way, as it does the contents
of a patch it refuses. A pass that unwinds, a subscriber of its events having panicked,
drops what its collections hold as it unwinds.

A measured reach holds the painted one. It is the same value but for two paragraphs: one only some
spans of which cast a shadow, where it is the box of the whole paragraph's ink under that shadow, and
one whose lines no layout holds yet, which answers a box larger by an em, the whitespace its lines end with
and the lines above and below that hold no ink (ADR-0491 §4). A child the wider box does not hide is painted, and
its parts decide whether it stays (§3).

A measure is taken as the node's paint: it clears the flags, spends the layer updates and keeps the
child paint orders that hit testing reads. A child that is painted after its measure (its ink shows
though its box does not, a shadow at the viewport's edge) therefore finds the flags below it spent,
so that paint compares every run with the previous content's and keeps none by flags (ADR-0304 §2).

Some subtrees only a paint can bound: one that holds a repaint boundary, a node whose paint panics or
one that reads back what it drew, one that is `Pinned`, one that is `Unbounded` (it fills the clips
around it, or draws under a transform), one whose reach is past what §3 keeps. A measure stops at a
repaint boundary, at a run its painter read back and at a scope the scene reads; it reads on past a
transform, since a clip of the subtree's own around it may still bound the whole, and past a child
only a paint bounds, since the paint then reads what was learned of the others. The walk answers a
`Walked`, and one slot a child (`ReachCache`) keeps what of it holds for the next walk:

```rust
struct Walked {
    reach: Reach,
    shown: Option<Reach>, // how far the parts reach that show (§3), None when none does
    measurable: bool, // a measure could have told the reach
}

struct Learned {
    child: RenderId,
    pass: u32,              // the pass that walked it
    edge: f32,              // §3's edge where it was walked
    rect: Option<[f32; 4]>, // None: no reach is kept
    paint_only: bool,       // no measure bounds it, or no reach of it is kept
}
```

A child whose slot says `paint_only` is painted without a measure before it. Each walk of a child
writes the whole slot, so the paint of a row whose spinner is gone has the next change measured
again, in view or not. A measure writes the slot of every child with siblings it passes under a clip, and a slot
this pass wrote is read though the child owes a paint: the mark of a composited-layer update stands
until the pass commits, whatever walk served it. So a node is measured at most once in a frame and
painted at most once for each place its parents put it at, whatever the depth of the row.

The layout box decides only which way a reach is learned. A box that lies says a child is
measured where it could have been painted at once, or the reverse, and the scene is the same.

### §5 A parent with one child keeps nothing

A single child is either all of what its parent shows or hidden with it, and the decision is
made at the nearest ancestor with several children. The cache (`ReachCache`, in the pipeline's
paint scratch) is a vector indexed by the render tree's slot, 40 bytes a slot (a `const` assertion
beside the type) up to the highest slot a reach was kept for. An entry names its node's id, so the
slot of a node that left the tree answers nothing for the node that took it; the vector is not
pruned.

### §6 A hidden repaint boundary is left out past a cache extent

Each committed boundary record keeps how far what shows of its content reaches, in its own space
(`BoundaryRecord::reach`), and a patch keeps it. What its own clips hide is not in it: a hidden row
answers the box of a measure in one frame and that of a paint in another, and neither the box nor
the row is in the scene. Placing a boundary serves it first, so its reach is the one this pass leaves
(a repaint's staged content, else the committed record's), moves it by the placement, grows it by
`KEPT_BOUNDARY_MARGIN` (250 units, a viewport's default cache extent) and returns it to the parent. A
boundary within that of the clips is placed and keeps its layer. When the grown reach is hidden, the
pass takes back what serving it did (`FragmentComposer::take_back`): its publishes, placements and
staged records, and those of every boundary its fresh content slotted, which are served no longer. The
boundary is not slotted and keeps no record and no retained layer once the pass commits. It loses the
scheduler's boundary flag there too (`release_dropped_layers`), so a mark for paint inside it walks on
to the boundary above, whose next paint reaches it again; a pass that unwinds keeps the record and the
flag, and a mark stops at the boundary as before. A later placement in the same pass that shows it
serves it again, and paints it again when the first serve spent its paint flags. A row that slotted a
boundary shows (§3), and keeps no reach where the one it has is hidden: a boundary that draws nothing
is slotted wherever no clip is open.

What leaves the scene goes whole. The end of a pass (`FragmentComposer::finish`, `paint/retire.rs`)
retires each boundary that a content of the last scene slotted and none of this pass does, and with
its record every boundary below it that no content of this pass slots. Two of them are reached by no
walk of the pass:

- a boundary the pass served alone, whose content slots others, before the content that places it
  left it out: its content of this pass goes with it, so what that slots is not slotted;
- a boundary that moved out of one the tree lost, to a place that does not slot it (behind a clip,
  under a transparent node): the owner keeps, with the node of each boundary removed from the tree,
  the boundaries its record slotted (`Orphan`), and those the scene still slots there go with it.

The parent's open run is sealed before each boundary child (`FragmentComposer::serve_mark`), slotted
or not. A slot cuts the run by itself, and a boundary whose own change takes it out of the clips
marks nothing above it, so without the cut a clean parent would keep the chunk it had before the
slot in place of its whole run
(`a_box_around_a_boundary_that_leaves_the_scene_keeps_its_ink`).

### §7 A placement follows the reach as it is

A parent places a boundary by the reach its record kept, and keeps that placement until it is
painted again. Three things keep the two equal:

- a boundary served alone whose reach is not its record's makes every record above it stale
  (`reach_stale`), forgets the reaches kept for every render object above it, so a row that holds
  it is walked again rather than left out by the reach it last painted, and the first content up
  the chain that placed one under a clip is painted again next frame;
- before a pass serves its queue, the records over each queued boundary are unsettled: one a clip
  would hide by its kept reach is painted again before it is left out;
- a boundary that a take-back unserved after its serve spent its flags (`retaken`) is painted again
  by its next serve, and keeps none of its old chunks: the dropped serve cleared the paint flags of
  the nodes it painted, so they cannot be told from clean ones.

### Consequences

- Good, because a drag of the window over 300 cards of wrapped text (60 widths, about ten cards in view)
  takes 2,554M instructions, where it took 2,862M: no glyph list is collected and no chunk composed for a
  card out of view.
- Good, because the first frame of a page draws what it shows: opening the dashboard's messages over
  1 000 orders takes 1,493M instructions, the mount of the orders before it included, where it took 1,538M.
- Good, because the frame after a hover over one of 3 000 rows takes 0.9 ms on the port of the
  gui-bench workbench ADR-0411 measured (37 ms when every row was walked and composed).
- Good, because a render object's author, a third party included, does nothing for it.
- Good, because the boundaries out of the scene hold no retained layer: memory follows what is near
  the view, not what was once painted.
- Good, because a child that is transparent (`skip_paint`) costs its row nothing: a row with an action
  shown on hover, an `Opacity` of 0, is measured and left out like any other.
- Bad, because a hidden subtree that owes a paint still runs the `paint` of its nodes. Their
  own work (a path built at paint, a text decoration laid out) is not saved, only what recording
  and composing it costs.
- Bad, because a painter that reads where its canvas is stays in the content wherever it is, unless a
  clip of its own bounds what it draws, and one that reads its commands back is painted, not measured,
  each time it owes a paint.
- Bad, because a hidden row that holds a repaint boundary is painted, its boundary served and
  taken back ([gaps](../gaps.md#a-hidden-row-that-holds-a-repaint-boundary-or-a-transform-is-painted-to-learn-its-reach)).
- Bad, because nothing with ink is left out where a transform lies between the clip and the ink: a
  transform scope around the children (a scaled or rotated scroll view), a node's transform effect
  (`RenderTransform` and the transitions built on it), and a row with such a node inside it, a
  turned chevron or a scaled badge, since the ink below it has no bound the row can use
  ([gaps](../gaps.md#a-hidden-row-that-holds-a-repaint-boundary-or-a-transform-is-painted-to-learn-its-reach)).
- Bad, because a composited-layer update of a node under a child that is left out is served by
  a repaint of the boundary and a walk of that child, each time, where a patch served it while
  the child was in the content: an opacity animating out of view costs its row's measure a tick.
- Bad, because under a clip a parent's runs around a child that draws nothing are two pictures
  where they were one: the mark taken before each child seals the parent's open run.
- Bad, because a scale below 1 that the scene applies above the content (a transform of a
  boundary above this one) is not known to a paint. Under one the edge is narrower than a device
  pixel, a child up to `1/scale` units past a clip is left out, and the pixel the clip's antialiased
  edge shares with it lacks the child's part in every frame
  ([gaps](../gaps.md#a-clip-in-a-nodes-own-content-under-an-ancestors-scale-below-1)). ADR-0425 §8
  decides where the edge then comes from.
- Bad, because a child that holds anything pinned is painted and stays in the content on every repaint
  of its boundary: a leader (a visibility or a geometry observer mounts one, a text field's handles
  follow one), a follower, an annotated region, a shader mask, a backdrop filter or a paint that
  reads its anchor
  ([gaps](../gaps.md#a-hidden-row-that-holds-a-repaint-boundary-or-a-transform-is-painted-to-learn-its-reach)).
- Bad, because a row that scrolls in from past the cache extent, in a fling faster than 250 units a
  frame, is painted fresh where its layer could have been reused, and the rows within the extent
  are walked and their slots placed on every repaint of the column.
- Bad, because the margin of §6 is one constant: under a viewport given a larger `cache_extent`, each
  row boundary past 250 units and within that extent is painted and taken back on every repaint of
  the viewport's content
  ([gaps](../gaps.md#a-list-with-a-larger-cache-extent-paints-its-far-rows-on-every-repaint)).
- Neutral, because a clip that is an effect (`RenderClipRect`) hides nothing from the walk. The
  viewports clip in their fragment, which is where a long list sits.
- Neutral, because hit testing and semantics do not read the scene's pictures and slots and see
  hidden children as before.

### Confirmation

Tests of `flui-rendering` (`tests/paint_reach.rs` where no other file is named, run by
`paint_matrix`), most of which compare the scene with a first paint under the same clips:

- §1: `a_clipped_subtree_reaches_as_far_as_its_clip`,
  `a_hidden_child_stays_under_a_scope_that_pins_or_moves_it`,
  `a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it`,
  `a_hidden_group_stays_while_a_child_of_it_is_not_laid_out`;
- §2: `a_clip_that_does_not_bound_the_children_hides_none_of_them`,
  `a_rounded_clip_hides_what_is_outside_it_unless_it_clips_nothing`,
  `a_clip_hides_only_what_is_painted_inside_it`, `a_clip_that_is_an_effect_leaves_no_child_out`,
  `a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out`,
  `a_transform_effect_that_comes_or_goes_cuts_the_runs_below_it_again`;
- §3: `a_child_a_clip_hides_is_left_out_of_the_scene_and_of_the_next_paint`,
  `a_scroll_brings_in_what_was_left_out_and_leaves_out_what_it_hides`,
  `ink_within_a_device_pixel_of_a_clip_is_not_left_out`,
  `a_clip_under_a_transform_hides_by_the_device_pixel_there`,
  `a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped`,
  `a_child_left_out_at_one_place_is_painted_with_its_effect_at_another`,
  `a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view`,
  `a_layer_update_below_a_hidden_child_of_a_boundary_is_served_by_a_paint`,
  `a_hidden_child_a_layout_grew_is_painted_again`,
  `a_pixel_ratio_change_forgets_the_reaches_of_the_old_recordings`,
  `a_layout_that_fails_below_a_hidden_child_still_owes_its_paint`,
  `a_paint_that_unwinds_forgets_every_reach`,
  `a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child`; in
  `tests/left_out_children.rs`, `a_transform_that_shrinks_lets_a_clean_child_reach_farther`,
  `between_clips_that_share_no_point_a_transform_shows_nothing`,
  `a_child_that_holds_an_empty_boundary_below_a_transform_stays`,
  `a_child_taken_out_at_one_place_leaves_no_count_behind`;
- §3's parts: `a_row_that_draws_only_around_the_window_is_left_out_of_it`, over every way the reach
  was learned, and the unit tests `a_fragment_shows_when_one_of_its_parts_does` and
  `a_part_is_judged_by_the_clips_open_where_it_was_drawn`;
- §4, in `tests/measured_children.rs`: `a_hidden_child_that_owes_a_paint_is_measured_and_not_drawn`
  (no node drawn, the counts of the frame),
  `a_child_painted_after_its_measure_shows_what_it_draws_now` (the spent flags),
  `a_hidden_row_keeps_the_order_it_paints_its_children_in`,
  `a_child_no_measure_answers_for_is_measured_once`,
  `a_measure_no_bound_came_of_is_not_repeated_below`,
  `a_child_too_far_to_keep_is_not_measured_again`, `a_pending_layer_update_is_measured_once`,
  `a_measure_of_a_row_walks_only_its_changed_children` and
  `a_hidden_child_is_measured_again_once_a_paint_could_bound_it` (the slot of a child),
  `a_reach_too_far_to_keep_leaves_no_older_one`,
  `a_strip_that_places_its_ink_is_painted_when_a_measure_finds_out`,
  `a_row_that_reads_back_its_drawing_is_painted`,
  `a_row_that_asks_where_its_drawing_is_is_measured_under_its_own_clip`,
  `a_row_that_draws_by_where_it_is_is_painted_wherever_that_is`,
  `a_hidden_row_with_an_invisible_child_is_measured`, `a_paint_that_panics_out_of_view_is_caught_once`,
  `a_panic_only_a_measure_meets_is_nobodys`, `a_canvas_a_painter_left_saved_is_not_the_next_ones`,
  `a_reach_measured_among_siblings_is_forgotten_by_a_measure_as_an_only_child`; in
  `tests/left_out_children.rs`, `what_a_row_recorded_for_no_scene_drops_with_the_pipeline_free`, over
  every walk that gives a caller's value up; in `tests/paint_reach.rs`,
  `a_hidden_child_that_changes_is_painted_and_shown_only_if_it_reaches_the_clip` (a box that is
  hidden over ink that shows); the unit test `a_measuring_recorder_keeps_the_extent_of_each_run`; in
  `flui-layer`, `what_a_painter_gives_up_drops_with_what_the_owner_releases`;
- §4, in `flui-painting`: `a_measuring_canvas_learns_the_extent_a_drawing_has`, over every style,
  placement and width of its text cases, `a_measure_collects_no_glyph`,
  `a_measured_view_reaches_where_it_is_drawn_and_collects_no_glyph` (`long_text_contract`),
  `a_painter_that_reads_or_replaces_a_measure_is_told_of`,
  `a_count_a_shadow_may_not_be_in_is_told_of`,
  `a_measure_hands_back_what_a_callers_code_may_drop`,
  `a_list_tells_which_paragraphs_another_holds`,
  `a_measuring_canvas_keeps_room_up_to_a_bound`; in `flui-objects`,
  `a_row_measured_out_of_view_shows_where_a_painted_one_does`, a contract over every row of the
  configuration table, which names the types drawn out of view;
- §5: `only_a_parent_of_several_children_leaves_one_out`,
  `a_parent_under_no_clip_seals_no_run_for_a_child`;
- §6 and §7: `a_hidden_repaint_boundary_is_left_out_with_its_layer`,
  `a_change_inside_a_hidden_repaint_boundary_is_painted_by_the_parent`,
  `a_boundary_left_out_at_one_place_is_placed_at_another`,
  `a_row_whose_boundary_moved_its_ink_is_walked_again`,
  `a_boundary_whose_ink_leaves_the_clip_is_left_out_by_the_next_frame`,
  `a_boundary_that_changes_with_its_parent_is_placed_by_its_new_reach`,
  `a_hidden_row_that_holds_a_repaint_boundary_is_left_out_whole`,
  `a_box_around_a_boundary_that_leaves_the_scene_keeps_its_ink`,
  `a_boundary_reaches_as_far_as_what_shows_of_it`, in `tests/left_out_boundaries.rs`
  `an_opacity_in_view_is_patched_beside_a_left_out_boundary`,
  `a_boundary_served_alone_and_then_hidden_takes_what_it_slots_along`,
  `a_boundary_moved_out_of_a_removed_one_to_where_it_is_hidden_leaves_the_scene`,
  `a_boundary_marked_below_one_that_moves_is_painted_where_it_lands` and
  `a_boundary_removed_between_a_pass_and_its_scene_retires_what_the_scene_holds`, and in `tests/subscriber_panics.rs`
  `a_paint_that_unwinds_lets_go_of_no_boundary`;
- all of it, over trees nobody wrote by hand: `a_retained_scene_is_a_fresh_one_after_random_edits`
  (`tests/random_edits.rs`), what shows after each frame and the whole scene once nothing is owed;
- the drops of §4: `two_recordings_whose_destructors_panic_are_each_let_go_of` (`tests/paint_panic.rs`)
  and, in `flui-layer`, `a_content_only_the_patch_held_drops_after_the_apply` and
  `contents_that_panic_as_they_drop_are_each_let_go_of`.

The unit tests of `reach.rs` hold the arithmetic, and `a_content_truncated_to_a_mark_drops_what_followed_it`,
`a_run_left_out_of_a_content_is_written_as_the_next_run` and
`runs_left_out_of_a_content_are_kept_up_to_the_spare_chunks` in `flui-layer` the truncation. In
`flui-widgets`, `a_scrolled_column_paints_its_visible_rows_and_matches_its_recomputation` counts the
nodes a scroll frame paints and compares each scene with its recomputation. The perf baselines hold
`nodes_painted` and `nodes_measured` for the scenarios with hidden rows:
`perf/baseline/dashboard_messages_resize_300.toml` and its neighbours of 1 000 and 3 000 cards for
the resize this record starts from, those of `crates/flui-widgets/perf/baseline/` for scrolled lists.

## Pros and cons of the options

### 1. A hidden child is measured

- Good, because the bound comes from the code that draws: `DisplayList::damage_extent` is what a
  run drew, and the measuring canvas computes the same value, or for text whose lines were counted a
  box that holds it (§4).
- Good, because the costly part of a text row, its glyph list, is never built for a row that does
  not show.
- Good, because a render object needs no second method, and one that knows nothing of measuring is
  measured rightly by its display list.
- Bad, because the `paint` of each hidden node still runs.
- Bad, because a child whose box lies and whose ink shows is walked twice in the frame it changes, and
  so is a hidden one that only a paint bounds (a transform, a repaint boundary, a read of the canvas
  in it), in its first frame: the measure that finds it out, then the paint. Its slot says so from then
  on.

### 2. A hidden child is painted and taken out (ADR-0411)

- Good, because there is one way to paint.
- Bad, because it is the measured cost: glyphs, pictures and entries for every row, each frame of
  a resize.

### 3. A cull rect pushed down

- Good, because a hidden subtree runs no `paint` at all.
- Bad, because a render object that ignores the rect paints anyway and one that reads it wrongly
  loses pixels.
- Bad, because the scene then depends on the rect, which a scroll changes: what comes in has to be
  painted, so each scroll frame marks paint. Blink expands the rect by 4 000 px around a scroller
  to bound that.

### 4. Ink bounds from layout

- Good, because the bound is known before the first paint and costs no walk.
- Bad, because every render object states it, shadows, strokes and overflowing text included, and
  a wrong one drops pixels with no test that fails.

### 5. The layout box

- Good, because it is there for nothing.
- Bad, because a shadow, an outline, a badge or overflowing text of a row whose box is just past
  the edge disappears. It decides here only which way the ink is learned.

### 6. Reuse a clean child's chunks

- Good, because it saves the walk of every clean child, in view or under no clip.
- Bad, because it does nothing for a child that owes a paint, and the hidden rows stay in the
  content, where each patch and the engine's walk grow with the page.
- Neutral, because it does not exclude option 1 and no record decides it: it needs one more rule,
  where a subtree's entries, effect slots and child slots lie in the previous content.

### 7. A repaint boundary per row, or a lazy list

- Good, because a hover then repaints one row, and a lazy list builds, lays out and paints only
  the rows near the view.
- Bad, because a boundary per row makes every row a scene node with a content of its own, and a
  change that does repaint the page still walks every row.
- Bad, because a lazy list is the application's choice: a scrolled form, a settings page and a
  table an application did not make lazy are valid trees whose paint should not cost the rows a
  clip hides.

### 8. Paint into the content, collect glyphs when they are first read

- Good, because there is one way to paint, and it saves the glyph lists of the rows a measure cannot
  bound too.
- Bad, because it leaves what hidden rows cost the scene: their commands, pictures and entries are 48M of the
  304M instructions §4 saves the paint pass in the resize of 300 cards (glyph lists are the rest), but most of
  its memory. A resize that measures them composes 1,873 layers in place of 37,369 and asks the heap for 53 MB
  in place of 94.
- Neutral, because §4 holds the same change where it draws: a paragraph's glyph list is collected by
  the first paint that draws it, and its extent needs none. It is not taken beside option 1 for the
  rows a measure cannot bound: a list collected at its first read is a cell the owner thread and the
  raster thread share, in every paragraph drawn, and those rows need none once a measure bounds them
  ([gaps](../gaps.md#a-hidden-row-that-holds-a-repaint-boundary-or-a-transform-is-painted-to-learn-its-reach)).

### 9. Declared paint containment

- Good, because a hidden subtree that declares it runs no `paint` at all.
- Bad, because the clip it adds is part of what it means: a shadow or a focus ring of the element is
  cut, so it cannot be a default, and a page whose author did not declare it pays as before.
- Neutral, because it does not exclude option 1, and FLUI has no widget that declares it: the clip of
  `ClipRect` is an effect, which bounds no reach (§2), so a row under one that holds a transform is
  still `Unbounded`. Reading a node's clip and transform effects into its reach is the step past
  that, and it needs no new promise of an application: a composited-layer update already forgets
  the reaches over its node (§3)
  ([gaps](../gaps.md#a-hidden-row-that-holds-a-repaint-boundary-or-a-transform-is-painted-to-learn-its-reach)).

### The margin of §6

- **250 units, chosen:** a row about to scroll in has its layer.
  `crates/flui-widgets/perf/baseline/list_10k_scroll_one_screen.toml` holds what a scrolled screen of
  such rows paints.
- **None:** the fewest layers. Every row that scrolls in is painted fresh, with more allocations:
  170 render objects in that scenario against 134, when
  [ADR-0442](ADR-0442-a-paint-leaves-out-a-hidden-repaint-boundary-past-a-cache-extent.md) chose the
  margin.
- **A boundary always kept, with only its slot skipped:** no placement depends on a reach. The row
  is walked down to its boundary on every repaint, and the retained layer of every row ever shown
  stays in memory.

## More information

Revisit when a viewport's own cache extent reaches the paint: §6's margin could then be the extent
of the viewport the boundary scrolls in. A page of tens of thousands of eager rows still pays each
hidden row's `paint` when all of them change; option 3 for the framework's own render objects, with
§4 as the answer for the others, is the step past that.
