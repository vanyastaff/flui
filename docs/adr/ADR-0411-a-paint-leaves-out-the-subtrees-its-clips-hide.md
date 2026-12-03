# ADR-0411: A paint leaves out the subtrees its clips hide

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the scene a paint writes, and the engine walk that skips what damage cannot reach),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation),
  [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) (a repaint
  boundary keeps its slot)
- **Sources:** Chromium `third_party/blink/renderer/core/paint/README.md`, "Cull rects"; Flutter
  3.50.1 `flow/layers/layer.h` (`Layer::needs_painting`) and `rendering/viewport.dart`
  (`RenderViewportBase.paint`); zortax/gui-bench (the workbench app and its hover probe)

## Context and problem statement

A repaint boundary that owes a paint walks every render object under it: each one records its
fragment and the composer appends its pictures and effects to the boundary's content. A scrolled
column of 3 000 rows is one boundary, so a hover over one row walked and composed all of them
although the viewport's clip shows about thirty. On the gui-bench workbench app
(`examples/gui_bench`, 3 000 rows, the headless profile `examples/gui_bench_profile.rs` on a
4-core VM) the frame after a hover took 37 ms, of which the walk and the composition of hidden
rows were all but 1 ms. The engine already skips what the damage cannot reach (ADR-0304), so the
hidden rows cost nothing at raster; they cost at paint.

Which subtrees may a paint leave out, and how does it know without asking every render object
for its bounds?

## Decision drivers

- A hover or a caret blink in a long scrolled page costs the visible rows, not the page: under
  1 ms of paint for one changed row among 3 000 on the profile above.
- The scene is a function of the render tree. ADR-0406 compares a retained scene with its
  recomputation, so what is left out cannot depend on which paints happened before.
- No render object declares ink bounds: a declaration that is too small loses pixels, and the
  recorded display list already knows the extent of what it drew.
- What the scene reads besides pixels (a repaint boundary's slot, a leader, a follower, an
  annotation) stays in the scene whatever the clips are.
- No new per-node cost on a paint that has no clip above it.

## Considered options

1. The paint walk returns each subtree's reach, a parent keeps it per child, and a child whose
   reach a fragment clip hides is left out.
2. A cull rect pushed down before paint, as Blink does: each render object is given the visible
   rect in its own space and skips itself.
3. A repaint boundary inserted by the framework around each child of a scrolled list.
4. Ink bounds computed at layout (Blink's visual overflow, Flutter's `paintBounds`) and tested
   against the clip at paint.
5. The engine's cull alone, as before.

### Option 1: the reach of a painted subtree

- Good, because the reach comes from the recording: `DisplayList::damage_extent` is the ink a
  run drew, and a clip scope bounds what is inside it.
- Good, because a clean hidden child costs one lookup and no walk.
- Good, because nothing changes for a render object's author.
- Bad, because a subtree is painted once before its reach is known, and a hidden subtree that
  owes a paint is painted and then taken out of the content.
- Bad, because a transform between the clip and the child is not mapped: under one, nothing is
  left out.

### Option 2: a cull rect pushed down

- Good, because a hidden subtree is never painted, not even once.
- Bad, because the rect has to be mapped through every transform and every scroll offset on the
  way down, and a render object that ignores it paints anyway.
- Bad, because a subtree left out of the recording has to be repainted when the rect changes, so
  each scroll frame marks paint on what it brings in. Blink expands the rect by 4 000 px around
  a scroller to bound that, and repaints when the scroll leaves the expansion.

### Option 3: a repaint boundary per row

- Good, because a hover then repaints one row. The tuned edition of the workbench app does it by
  hand: 13 ms a hover in the suite's run against 89 ms.
- Bad, because every row becomes a scene node with its own content, 3 000 of them, and a change
  that does repaint the page (a theme, a filter) still walks every row.
- Bad, because the framework would guess where boundaries belong.

### Option 4: ink bounds from layout

- Good, because the bound is known before the first paint.
- Bad, because every render object has to state it, shadows, strokes and overflowing text
  included, and a wrong one drops pixels with no test that fails.

### Option 5: the engine's cull alone

- Good, because it is already built.
- Bad, because it is the measured 37 ms.

## Decision

Chosen option: 1, because it meets the paint budget with no declaration from a render object and
keeps the scene a function of the tree. Option 2 is the stronger design for a page scrolled far
past a first paint of every row, and it stays open as a later step: it needs the mapped rect the
transform case of this option lacks.

### §1 A painted subtree returns its reach

`paint_subtree` returns a `Reach` (`crates/flui-rendering/src/pipeline/owner/paint/reach.rs`), in
the space of the content it painted into:

```rust
enum Reach {
    Nothing,            // drew nothing
    Within(Rect<f64>),  // every pixel lies in the rect
    Unbounded,          // may draw anywhere its clips allow
    Pinned,             // read by the scene besides its pixels
}
```

A run adds the damage extent of its display list. A fragment scope closes over the reach inside
it: a rect or rounded-rect clip whose behaviour is not `Clip::None` intersects it, a transform
scope or the node's own transform effect makes a bounded reach `Unbounded`, and a shader mask, a
backdrop filter, an annotated region, a leader and a follower make it `Pinned`. A repaint
boundary child, a child skipped by `skip_paint` or still owing layout, and a paint that read its
anchor are `Pinned`.

### §2 Only a fragment clip narrows what shows

The walk carries a `Cull` (`Open`, `To(Rect)`, `Shut`) down to each child: the intersection of
the rect and rounded-rect clip scopes open around it in the content's own space. Inside a
transform scope, under a node's own transform effect and inside a pinned scope it is `Open`
again. A clip a render object declares as an effect does not narrow it: a composited-layer
update replaces such a clip without a paint, so no paint may depend on it.

### §3 A hidden child is never in the content

At a parent with more than one child, a child that is not a repaint boundary is left out when
its reach, grown by one logical pixel for the antialiased edge, shares no point with the cull:

- a child that owes no paint work (`RenderNode::owes_paint_work`) and has a kept reach is not
  walked at all;
- any other child is painted, its reach is kept, and when that reach is hidden the composer
  returns to the mark taken before the child (`Composer::mark`, `Composer::leave_out`,
  `ContentBuilder::truncate` in `flui-layer`), which drops the pictures and effect entries the
  child added.

Both paths decide by the kept value, so a scene holds a subtree exactly when its reach meets the
clips, whichever paints came before. A reach is kept relative to the child's paint origin as
four `f32` rounded outward, which lets a scroll move it without a paint; a reach past 4 000 000
logical pixels from the origin is not kept. It is forgotten before the child is painted, so a
paint that fails or unwinds leaves none.

A composited-layer update of a node below a child that is left out has no layer in the content
to patch. The boundary repaints, the child is still left out, and the node's request stays on
the node until a paint reaches it, which reads the effects it has then. No such update can bring
the child into the clip: a transform makes the reach `Unbounded`, a zero alpha makes it
`Pinned`, and an effect clip never narrowed it.

### §4 A parent with one child keeps nothing

A single child is either all of what its parent shows or hidden with it, and the decision is
made at the nearest ancestor with several children. The cache holds one entry per child of such
parents, in the pipeline's paint scratch.

### Consequences

- Good, because the frame after a hover over one of 3 000 rows takes 0.9 ms on the profile
  (37 ms before), and the frame after a filter change that leaves the layout alone takes 1 ms
  (45 ms before).
- Good, because a scene holds fewer chunks: the engine's walk, the damage sort and the recording
  cache see about thirty rows of the 3 000.
- Bad, because the first paint of a page and any change that marks every row still paint every
  row once.
- Bad, because nothing is left out under a transform between the clip and the children, as in a
  scaled or rotated scroll view.
- Neutral, because a clip that is an effect (`RenderClipRect`) hides nothing from the walk. The
  viewports clip in their fragment, which is where a long list sits.
- Neutral, because hit testing and semantics do not read the scene's pictures and see hidden
  children as before.

### Confirmation

Tests of `flui-rendering` (`tests/paint_reach.rs`, run by `paint_matrix`):
`a_child_a_clip_hides_is_left_out_of_the_scene_and_of_the_next_paint`,
`a_scroll_brings_in_what_was_left_out_and_leaves_out_what_it_hides` (the scrolled scene equals a
first paint under that scroll),
`a_hidden_child_that_changes_is_painted_and_shown_only_if_it_reaches_the_clip`,
`a_hidden_repaint_boundary_keeps_its_layer`,
`a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view`,
`a_clip_that_does_not_bound_the_children_hides_none_of_them`,
`a_rounded_clip_hides_what_is_outside_it_unless_it_clips_nothing`,
`a_clip_hides_only_what_is_painted_inside_it`, `a_clipped_subtree_reaches_as_far_as_its_clip`,
`a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped`,
`a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out`,
`only_a_parent_of_several_children_leaves_one_out` (§4),
`a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child`,
`a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it` and
`a_child_left_out_at_one_place_is_painted_with_its_effect_at_another`; the unit tests of
`reach.rs`; and
`a_content_truncated_to_a_mark_drops_what_followed_it` in `flui-layer`.
`flui-widgets` holds the widget scenario: `a_scrolled_column_paints_its_visible_rows_and_matches_its_recomputation`
counts the nodes a scroll frame paints and compares each scene with its recomputation (ADR-0406).
