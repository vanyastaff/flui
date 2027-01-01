# ADR-0490: A paint draws the subtrees its clips show and measures the ones they hide

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0411](ADR-0411-a-paint-leaves-out-the-subtrees-its-clips-hide.md) and
  [ADR-0442](ADR-0442-a-paint-leaves-out-a-hidden-repaint-boundary-past-a-cache-extent.md). This
  record states their rule whole, with §4 new: a hidden subtree that owes a paint is no longer
  painted to learn that a clip hides it.
- **Superseded-by:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8, and [ADR-0539](ADR-0539-a-clip-hides-what-lies-more-than-a-unit-past-it-whatever-map-stands-above.md) in its place, for §3's edge, with
  the Consequences bullet on a scale below 1 only;
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) §6 for
  what a node's own effects make of its reach and of the cull below it (§1, §2, §3), the maps above a
  node blurred by its own filter (§3) and when a refused patch is known (§7) only
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the scene a paint writes, and the engine walk that skips what damage cannot reach),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8 (the scale above a content, which it gave §3's edge),
  [ADR-0441](ADR-0441-a-viewport-is-a-repaint-boundary.md) (a viewport is a repaint boundary),
  [ADR-0478](ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md)
  (a paint that panics; a measure is one)
- **Revised:** 2026-12-23: a painter may state the bound of a drawing around the drawing itself, which a
  measure takes in place of running it (§4, options 10 to 16, the third driver); and §4 names the paragraph
  whose lines no layout holds yet among the ones a measure answers a larger box for (ADR-0491 §4). 2026-12-25: a
  repaint steps over hidden children by blocks of 16 (§5). 2026-12-30: that larger box holds the paragraph's span
  backgrounds and decorations too, whose count a measure does not tell (§4); and
  option 6 is built beside the chosen ones (ADR-0304 §2); a moved space carries the reach and the cull over its edge (§1, §2, ADR-0622). 2027-01-01: Confirmation names the `long_text` test module directly (`#[test]` per scenario).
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
  clip path"); `linebender/xilem@f6fd36d7` `masonry_core/src/core/contexts.rs:940-963`
  (`set_paint_insets`); `slint-ui/slint@443908da` `internal/core/items.rs:205-212`
  (`ItemVTable::bounding_rect`) and `internal/core/partial_renderer.rs:635-662` (`filter_item`);
  `emilk/egui@21a8dcf4` `crates/egui/src/ui.rs:702-708` (`is_rect_visible`)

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
- The bound of a subtree's ink comes from the code that draws it. A bound stated anywhere else (a method
  of the render object, a value kept by its layout) goes on saying what the drawing no longer does, loses
  pixels and fails no test; and a third party's object, which states none, has to be bounded all the same.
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

How a measure learns the ink of a painter whose drawing is costly to build, beside option 1:

10. The painter states a bound around the drawing, and the bound counts as its extent in both walks.
11. The same bound, but a paint counts the ink it drew, and a paint that finds it outside the bound marks the
    run as one only a paint answers for.
12. A type of its own for what a bounded drawing may call, without `restore`, `reset` and `take_recording`.
13. A method of the render object that states its ink, as Slint's items have.
14. A bound layout sets, as masonry's widgets do.
15. A type whose `paint` is the trait's default is known by its `TypeId` and not called.
16. The painter asks whether it shows, as in egui.

## Decision

Chosen options: 1, because it is the only one that draws nothing for a hidden subtree and still
reads the bound of its ink from the code that would draw it, and 10 within it, because the bound then stands
in that code, around the drawing it speaks of, and both walks count the same. Option 6 stands beside them for
the clean children in view: [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
§2 takes what such a child left over without a walk.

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
had it been started elsewhere (`RecordedFragment::moves_with_start`). A run whose painter set the canvas
transform outright, read where the canvas or its bounds are, read back its commands or started a
recording of its own adds `Unbounded`, drawn or not: its ink may not move with the node, so no reach is
kept for it. What it set or read inside a drawing it bounded does not count (§4). A clip the painter opened around the run still bounds it. No method of the `Canvas` the
painter holds starts a lent recording, so none takes the answer back.

A fragment scope closes over the reach inside it: a rect or rounded-rect clip whose behaviour is not
`Clip::None` leaves of it what the clip shows (§3's edge included), a moved space
([ADR-0622](ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md))
moves it by what the space moves by, a transform scope or the node's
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
scope a cull that is not `Shut` is `Open` again: no transform shows what no clip leaves room for. Inside a
moved space it is the same cull, less what the space moves by. A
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
| A transform above the child that now shrinks more | nothing forgets: a clip's edge is a unit wide whatever the map (ADR-0539) |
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
`paint/node.rs`), so the same `paint` runs with the same gates, panic containment and flags. A node whose
picture is that of its children (`RenderObject::only_holds_children`) has its `paint` called by neither:
its fragment is known. Three things
differ:

- **The canvas measures.** The recorder lends the painter the canvas of a `MeasuringCanvas`
  (`crates/flui-painting/src/canvas/measuring.rs`), which starts a recording with `start_at` and ends
  it with `take() -> Measured`: the extent, whether the recording moves with its start (§1), whether
  the painter drew without reading back a command it had drawn, and the recording itself where a
  caller's value is in it. Text goes through `Canvas::draw_or_measure(outline, draw)`: a measuring
  canvas adds the outline, the ink of the laid-out lines or the box that holds the ink of counted ones
  (`ParagraphLayout::ink`), and never runs
  `draw`, which collects the glyph list; the text a `TextPainter` lays out and each block of a
  `LongTextPainter` go through it alike. The canvas counts what it left unbuilt, so `Canvas::len`,
  `is_empty` and `bounds` answer as a drawing canvas does, but for a bounded drawing (below). Its list lacks the
  texts and the commands of the bounded drawings. A painter that takes
  the list (`display_list`, `take_recording`), empties the canvas (`reset`) or puts another in its
  place could draw by an answer a paint would not give, and so could one that asks for the count or the
  bounds after a bounded drawing (below), a text's backgrounds or decorations, which a measure adds as one box
  where its lines stand in no layout, or a text's shadow, which is known to cast nothing only once it
  is built (`Canvas::draw_or_measure_in_doubt`). The measure stops there, whatever clip is open, and the child is
  painted, then and in every later walk, since a paint tells of such a read too
  (`RecordedFragment::drawn_blind`).
- **The operations are replayed into the reach alone** (`FragmentReach`, which the paint walk
  shares): no run, layer or slot goes to the composer.
- **A drawing its painter bounded is not run**, nor are the loans of text made that it would have asked for.

**A painter may bound a drawing.** It states the bound around the drawing:

```rust
impl Canvas {
    pub fn draw_within(&mut self, bounds: Rect<f64>, draw: impl FnOnce(&mut Canvas));
}
impl<A: Arity> PaintContext<'_, A> {
    pub fn draw_within(&mut self, bounds: Rect<f64>, draw: impl FnOnce(&mut Canvas));
}
impl CustomPaintContext<'_> {
    pub fn draw_within(&mut self, bounds: Rect<f64>, draw: impl FnOnce(&mut CustomPaintContext<'_>));
}
```

`bounds` lies in the space the canvas draws in at the call and holds every pixel `draw` changes, the reach
of a blur included and the pixel an antialiased edge shares left out. A clip on the canvas cuts what counts;
one the canvas does not know of (a clipping parent, a clip scope of the context) does not, since the painter
states its bound without knowing what is around it. `draw` only draws, on the canvas it is lent: it may not
have run for a node that is on no screen.

- **The bound is the extent of the drawing in both walks.** A measure adds `bounds`, cut by the open clips,
  and does not call `draw`. A paint calls `draw`, and what the list says it reaches (`damage_extent`) is what
  it said before the call and the same `bounds`, not the count of the commands `draw` recorded, which is
  wider than their ink for a stroke, a miter or a blur under a clip. So the reach of a row is the same
  whether it was painted or measured, a wrong bound included, and the frame's damage is read from the bound
  too: a loose one costs a hidden row painted near the edge of a clip and pixels drawn again around a
  drawing that changed. The part of the extent that others replace (`volatile_extent`, a texture) stays the
  commands' own count.
- **A drawing that records no command reaches nothing** in the list it was made in, where a measure of it
  says the bound. The bound then only sends the row to a paint, which decides (§3).
- **`draw` is a scope of the canvas.** The transform, the clip and the saves it leaves are put back when it
  ends, by a panic too, and a `restore` in it reaches no save made before it. A drawing that ends with a clip
  open outside a save of its own is put in one, from its first command to its last, so one that opens no
  clip costs its list no command.
- **`draw` may not start the canvas anew.** One that resets the canvas, takes its recording or puts another
  in its place leaves a canvas a measure, which does not run it, takes for the one that was lent, so the scene
  would depend on whether the row has shown. What tells is the canvas after the call: one with fewer commands or
  with other saves than stood on it at the call. A build with debug assertions panics there. In a release build
  nothing is put back, no bound is counted and the run counts as read back: once painted, only a paint answers
  for the row.
- **What `draw` reads bounds nothing.** Where its canvas is and what it drew are answers to a drawing that
  stays in `bounds` whatever they are, so the run still moves with its start and is still drawn blind. What
  the canvas counts after the call (`Canvas::len`, `is_empty`, `bounds`) is in doubt, as after a text's
  shadow, on the canvas `draw` drew on and on one opened later in the same run.
- **A bound of no area is a bound**, and one that is not finite is `DamageExtent::Unbounded`. A canvas under a
  refused transform draws nothing, so neither walk calls `draw` there.
- **No loan is recorded for a drawing that was not run.** The bound holds whatever font or pixel ratio `draw`
  would have read, and the paint that shows the node makes the loan.

Where the recorder that measures has no canvas open, no canvas is started: the bound joins what the run
reaches, and a run is one operation of the fragment however many bounded drawings it has, since parts judged
one by one (§3) would keep a row a paint of the run leaves out. A node all of whose drawing is bounded
costs its measure a call of `paint` and a rect. `RenderCustomPaint` therefore opens the save around its painter
with the first use of the canvas, and `CustomPaintContext` takes the canvas from the recorder when it is asked
for it.

**A bound that is too small is a defect of the painter, and a build with debug assertions says so.** After
`draw` it goes over the commands `draw` recorded and panics, as the node's paint panic, where one surely inks
a place outside `bounds`. It judges a closed list: a rect, a rounded one, a superellipse, a circle and an oval,
filled or with half their stroke, a line with half its width and without its caps, and a fill of the whole
canvas, each in a plain colour (no shader, no mask, no dash, a blend mode that draws over what is there).
These touch each side of the box it takes of them. It judges them under a transform that moves and scales, with no
clip and no layer open on the canvas, and lets ink past by a twentieth of a unit; a fill of the whole canvas it
refuses under a turn too. Everything else passes, a glyph, an image, a blur, a path and any shape that is turned
among it, so a bound that holds is not refused and one that is too small may pass. The words name the painter's
fault without the `BUG: ` that marks one of FLUI's (`docs/PANIC-POLICY.md`). A release build does not look: ink
past the bound is missing where a clip hides the bound, and a frame that draws a part of the window again may
clear it or leave it, since what the engine draws again is found by the bound too
(`flui-layer/src/scene/cull.rs`).

A clip that is open at the call cuts the bound as it cuts a drawing. These state a bound: the coloured box, and
the containers, the decorated boxes (plain, animated and sliver) and the table rows whose decoration states how far it draws
(`BoxDecoration::ink_bounds`: no outer shadow, no image, no border side that reaches in past the opposite edge; what
of a border lies outside the box widens the bound); a paragraph whose
layout holds its lines (`TextPainter::ink_bounds`); and the linear progress bar of `flui-material`. A paragraph
with a shadow, a background, a decoration or a cut line says how far it reaches below the context, by
`draw_or_measure`.

What a painter reads from a lent canvas holds for that call. One that keeps an answer for a later
paint (`paint` takes `&self`, so it would be in a cell of the node) draws by a list its text is
missing from, in view too: `PaintContext::canvas` states the contract, and no type holds it.

A panic in a measure is the node's, as one in a paint is (ADR-0478): it is caught once, reported,
and the node's box is filled where the child is painted after all. The exception is a painter that read
its commands back, as above, since what it panicked at may be the missing text. Nothing is reported or
poisoned for it, and the paint that follows calls it again: a panic there is the node's, and it is
the second one that is reported. On the Web a panic aborts, so a painter that takes a text's command for
granted in the list it reads back (`expect` on the last one) ends the application when its row is
hidden, and not while it shows.

A node its last paint poisoned is not measured. A measure that comes to one stops before it enters the node, as
at a node only a paint bounds, so the marks of the node stand and the paint that follows finds the retry they
ask for as if no measure had been made. Only a paint runs all of what the node draws, so only a paint takes it
out of the table of the poisoned.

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

A measured reach holds the painted one, a bounded drawing's bound in both. It is the same value but for a
bounded drawing that records no command, a decoration with nothing in it say, which a paint keeps no reach of,
and two paragraphs: one only some
spans of which cast a shadow, where it is the box of the whole paragraph's ink under that shadow, and
one whose lines no layout holds yet, which answers a box larger by an em, the whitespace its lines end with
and the lines above and below that hold no ink, and larger still by a few thicknesses of its decorations
(ADR-0491 §4). A child the wider box does not hide is painted, and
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
`WalkReport`, and one slot a child (`ReachCache`) keeps what of it holds for the next walk:

```rust
struct Walked {
    reach: Reach,
    shown: Option<Reach>, // how far the parts reach that show (§3), None when none does
    measurable: bool, // a measure could have told the reach
}

struct Learned {
    generation: Generation, // of the child, whose slot is the place this stands at
    pass: u32,              // the pass that walked it
    edges: [f32; 4],
    bounded: bool,          // unset: no reach is kept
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
paint scratch) is a vector indexed by the render tree's slot, 28 bytes a slot (a `const` assertion
beside the type) up to the highest slot a reach was kept for. An entry holds its node's generation, so the
slot of a node that left the tree answers nothing for the node that took it; the vector is not
pruned.

A parent of many children does not ask the cache for each on every repaint. Its children fall into
blocks of 16 neighbours (`BLOCK`, `paint/child_blocks.rs`), and a block of which every child has a
kept reach holds the union of them. Where the clips hide the union the walk steps over the block: it
takes one mark, records the slots as painted in their order, as it does for a child left out, and
answers its parent with the union. Every other block is looked at child by child, as above, and
learned again.

A block is a second copy of what §3 keeps, so it is read only while its source stands:

| What changes | What the block does |
|---|---|
| The parent is laid out, or its child list is edited | the blocks are of one layout generation and one count of edits, so a reorder is seen where the layout after it fails and commits no generation; under another they are empty |
| A mark for paint at the parent or below it, or a reach forgotten below it (§3's table) | both pass through the parent, and each of its blocks then asks its children once whether their kept reaches stand: when a paint next comes to that block, which need not be the next paint of the parent |
| The parent is painted elsewhere | the union moves with it; the sums that place it round otherwise than a child's do, so one that comes within 1/1024 of the clip, or past 2³², or whose parent stands past it, is looked at child by child |
| A measure of the parent | the blocks are dropped |
| A paint of the parent that panics | the blocks stay, and ask their children once the parent is painted again, which takes a mark of its own |
| The pixel ratio, a pass that fails or unwinds | dropped with the reaches |

The blocks lie beside the reaches, by parent, and leave with a parent that leaves the tree.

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
- Good, because a repaint of a long column grows little with the rows it hides (§5). Over the dashboard's
  3 000 orders the frames of a click that compares two charts take 3.5 ms together where they took 7.1, those
  of a hover over a row 0.39 where they took 0.78 and those of a wheel notch 3.9 where they took 6.3 (release,
  headless); over 300 orders the click takes 2.8 ms.
- Good, because a render object's author, a third party included, does nothing for it, and one whose drawing is
  costly to build may state a rect around it.
- Good, because a page of 300 cards that opens with ten in view measures the rest without a decoration, a bar or
  a paragraph drawn: the switch back to it takes 82.5M instructions where it took 88.5M, the switch there 54.8M
  where it took 55.4M.
- Good, because the boundaries out of the scene hold no retained layer: memory follows what is near
  the view, not what was once painted.
- Good, because a child that is transparent (`skip_paint`) costs its row nothing: a row with an action
  shown on hover, an `Opacity` of 0, is measured and left out like any other.
- Bad, because a hidden subtree that owes a paint still runs the `paint` of its nodes. Their
  own work (a path built at paint, a text decoration laid out) is saved only inside a `draw_within`;
  outside one, what is saved is what recording and composing it costs.
- Bad, because a painter's bound that is too small loses the ink past it where a clip hides the bound and, in a
  frame that draws a part of the window, elsewhere; and a debug build tells of it only once the node is painted
  and only of what it can judge (§4).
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
  edge shares with it lacks the child's part in every frame.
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

Tests of `flui-rendering` (`tests/paint_reach.rs` where no other file is named),
most of which compare the scene with a first paint under the same clips:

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
  `a_clip_hides_what_is_a_unit_past_it_at_every_pixel_ratio`,
  `a_map_above_a_clip_changes_none_of_the_children_it_hides`,
  `a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped`,
  `a_child_left_out_at_one_place_is_painted_with_its_effect_at_another`,
  `a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view`,
  `a_layer_update_below_a_hidden_child_of_a_boundary_is_served_by_a_paint`,
  `a_hidden_child_a_layout_grew_is_painted_again`,
  `a_pixel_ratio_change_forgets_the_reaches_of_the_old_recordings`,
  `a_layout_that_fails_below_a_hidden_child_still_owes_its_paint`,
  `a_paint_that_unwinds_forgets_every_reach`,
  `a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child`; in
  `tests/left_out_children.rs`, `a_transform_that_shrinks_leaves_out_the_same_clean_child`,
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
- §4's bounded drawings, in `flui-painting`: `a_bounded_drawing_reaches_its_bound_whether_drawn_or_measured`
  (every kind of bound, transform and clip), `a_bounded_drawing_is_a_scope_of_its_canvas` (each thing a drawing
  can leave open or take, a panic included), `a_bounded_drawing_that_starts_the_canvas_anew_is_refused_and_leaves_it_so`,
  `a_count_after_a_bounded_drawing_is_in_doubt`, `a_bound_adds_no_volatile_part_and_no_empty_drawing`,
  `a_bound_its_ink_leaves_is_refused` with `a_bound_that_holds_is_never_refused`,
  `a_text_states_its_ink_where_its_lines_tell_it` and `a_decoration_stays_in_the_bounds_it_states`; in
  `flui-rendering`, `tests/bounded_drawings.rs`:
  `a_measure_takes_the_bound_of_a_drawing_and_does_not_run_it` (right, loose and wrong, before the row was in view
  and after), `what_a_bounded_drawing_reads_does_not_unbound_its_row`,
  `a_canvas_opened_after_a_bounded_drawing_counts_in_doubt`,
  `a_bounded_drawing_that_panics_is_reported_once_however_often_it_hides`,
  `a_bound_of_a_row_that_panics_is_not_the_next_ones`, `a_bound_its_ink_leaves_fails_the_paint_of_its_row`,
  `a_bounded_painter_shapes_its_text_where_it_shows`, and `a_measuring_recorder_keeps_the_extent_of_each_run`
  over runs of several drawings; random edits (`a_retained_scene_is_a_fresh_one_after_random_edits`) bound most of
  their strips, in a quarter of the runs by any bound; in `flui-objects`, every row of the configuration table is
  painted in a build that checks its bounds, and `a_type_that_bounds_all_it_draws_is_lent_no_canvas_out_of_view`
  names those whose rows draw to be measured, as the table configures them;
- §4's poisoned nodes: `a_poisoned_row_is_painted_not_measured`,
  `a_panic_after_a_run_that_was_read_back_is_reported` (`tests/measured_children.rs`) and
  `a_mended_strip_under_a_row_that_panics_is_painted_once_the_row_is` (`tests/bounded_drawings.rs`);
- §4, in `flui-painting`: `a_measuring_canvas_learns_the_extent_a_drawing_has`, over every style,
  placement and width of its text cases, `a_measure_collects_no_glyph`,
  `a_measured_view_reaches_where_it_is_drawn_and_collects_no_glyph` (`tests/long_text.rs`),
  `a_painter_that_reads_or_replaces_a_measure_is_told_of`,
  `a_count_a_shadow_may_not_be_in_is_told_of`,
  `a_measure_hands_back_what_a_callers_code_may_drop`,
  `a_list_tells_which_paragraphs_another_holds`,
  `a_measuring_canvas_keeps_room_up_to_a_bound`; in `flui-objects`,
  `a_row_measured_out_of_view_shows_where_a_painted_one_does`, a contract over every row of the
  configuration table, which names the types drawn out of view;
- §5: `only_a_parent_of_several_children_leaves_one_out`,
  `a_parent_under_no_clip_seals_no_run_for_a_child`;
- §5's blocks: in `tests/hidden_blocks.rs`,
  `a_repaint_of_a_long_column_looks_at_the_rows_of_the_blocks_in_view` (3 000 rows, by the count
  `PipelineProbes::children_looked_at`), `a_row_that_changes_as_a_measure_of_its_column_panics_shows`,
  `a_row_measured_with_its_column_out_of_view_shows_when_it_is_back`,
  `a_row_that_changed_while_it_was_not_painted_is_looked_at_when_it_is`,
  `a_row_that_changed_places_before_a_failed_layout_shows`,
  `a_column_that_stepped_over_its_rows_still_reaches_them` and
  `a_row_a_new_pixel_ratio_brings_into_view_shows`; the unit tests of
  `paint/child_blocks.rs`, `a_run_of_slots_is_painted_as_each_of_them_in_turn` and
  `a_run_is_recorded_as_its_children_painted_in_turn`; and the runs of
  `a_retained_scene_is_a_fresh_one_after_random_edits` over a column of 40 subtrees, painted once, twice, in
  scopes, in part and in reverse;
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
- Bad, because the `paint` of each hidden node still runs, all of it but what it draws in a stated bound.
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
- Neutral, because it does not exclude option 1: it needs one more rule, where a subtree's entries, effect
  slots and child slots lie in the previous content, which ADR-0304 §2 gives.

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

### 10. A bound stated around the drawing, which counts in both walks

- Good, because the statement stands beside the code it speaks of, inside the only `paint` there is: the
  children, their order, the scopes and the effects are read from the same call as before.
- Good, because the scene stays a function of the tree whatever the bound says: no state tells a row that was
  painted from one that was measured.
- Good, because a painter whose drawing is long (a chart of ten thousand points in each row of a list) is
  called and does not draw while it is hidden.
- Bad, because a bound can be wrong, which a list's own count cannot. The check of a debug build finds what
  surely leaves it, and a glyph, a mesh or a drawing under a turn is not looked at.
- Bad, because what a frame draws again is found by the bound too: ink past a wrong one shows after a frame that
  draws the whole window and may be missing after one that draws a part.

### 11. A bound a paint does not count

- Good, because a frame's damage never takes the painter's word, and a release build finds a wrong bound too.
- Bad, because the two walks then answer differently for a bound that holds: the count of a stroke is wider than
  its ink, and the one of a blur under a clip is the whole clip, so a row that was measured is left out where the
  same row, painted, stays.
- Bad, because the count is no judge of the bound: a border drawn inside its box counts as leaving it.

### 12. A canvas type for a bounded drawing

- Good, because the compiler refuses a `restore`, a `reset` or a recording taken inside one.
- Bad, because every painter of the framework draws on a `&mut Canvas` (`TextPainter::paint`,
  `BoxDecoration::paint`, an image's): the type would repeat the drawing half of `Canvas` and each painter would
  take both, or it would hand the canvas out and refuse nothing.
- Neutral, because option 10 meets what it would refuse as the painter runs: a `restore` stops at the scope, and
  a debug build panics where the canvas was reset or replaced (§4).

### 13. A method of the render object states its ink

`fn own_ink(&self, size: Size) -> OwnInk` with `Unstated`, `Nothing` and `Within(Rect)`, read by the measure in
place of `paint`. Slint's items have such a method (`ItemVTable::bounding_rect`), its partial renderer leaves an
item out by it, and nothing there compares it with what the item draws.

- Good, because it is the cheapest: a node that states its ink is a virtual call. The switch back takes 77.7M
  instructions and the switch there 53.4M, 4.1M and 1.1M under option 10's, a prototype of each.
- Bad, because it states what `paint` does with everything else too: that the children are painted once each, in
  order, where layout put them, outside any scope, and that the anchor is not read. Each clause can be broken
  by a change of `paint` in the same file with nothing to tell.
- Bad, because what a wrong answer leaves out is a subtree, not a drawing.

### 14. A bound set by layout

masonry's `LayoutCtx::set_paint_insets` has a widget say in layout how far it overpaints its box.

- Good, because the bound is known before any paint, and a fold of it over the subtree would answer for a row
  without a walk.
- Bad, because a change that only repaints (a shadow's elevation, a focus ring) leaves it stale, so every such
  setter owes a layout or a second path.

### 15. A type whose `paint` is the trait's default is known by its `TypeId`

- Good, because it is true by construction: only the default body can record that it ran, and a type that
  keeps it draws nothing and paints its children in order. The walk could skip `record_node` for them, 1.7M
  instructions of the switch back beside option 10.
- Bad, because it is a second route through a measure that has to keep every rule of the first one (effects, the
  anchor, a poisoned node, the order of the children), for a fiftieth of the switch.

### 16. A painter asks whether it shows

egui's `Ui::is_rect_visible` has the widget skip its own painting out of the clip.

- Good, because the painter saves whatever it likes.
- Bad, because a walk that learns how far a subtree reaches would have to be told the rect, and a painter that
  draws nothing out of view tells it that nothing is there: the scene would depend on where the row was measured.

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
