# ADR-0411: A paint leaves out the subtrees its clips hide

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Superseded-by:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md) for §3's edge at a content's root and
  the Consequences bullet on a scale below 1 only: the edge comes from the factors the boundaries
  above the content keep.
- **Superseded-by:** [ADR-0442](ADR-0442-a-paint-leaves-out-a-hidden-repaint-boundary-past-a-cache-extent.md)
  for §1's repaint boundary child, §3's exception for a repaint boundary and the Consequences bullet
  on a child that holds a repaint boundary of its own: a parent places a boundary by its content's
  reach, grown by a viewport's cache extent, and leaves it out past that.
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the scene a paint writes, and the engine walk that skips what damage cannot reach),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation),
  [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) (a repaint
  boundary keeps its slot)
- **Sources:** `chromium/chromium@d3196b84`
  `third_party/blink/renderer/platform/graphics/paint/cull_rect.cc:49-70` (a cull rect is kept
  until a scroll moves it far enough, and is expanded by twice that distance) and
  `third_party/blink/common/features.cc:612-620` (the expansion: 4 000 px, 2 000 on Android);
  `flutter/flutter@ae9b586f` (3.50.1) `engine/src/flutter/flow/layers/layer.h:218`
  (`Layer::needs_painting`, the cull at raster) and
  `packages/flutter/lib/src/rendering/viewport.dart:993-999` (a viewport paints the slivers
  that are visible); `zortax/gui-bench@09e4a1f2` (the workbench app and its hover probe)

## Context and problem statement

A repaint boundary that owes a paint walks every render object under it: each one records its
fragment and the composer appends its pictures and effects to the boundary's content. A scrolled
column of 3 000 rows is one boundary, so a hover over one row walked and composed all of them
although the viewport's clip shows about thirty. On a port of the gui-bench workbench app to
FLUI (3 000 eager rows, mounted headless on a 4-core VM; the port is not in this repository)
the frame after a hover took 37 ms, of which the walk and the composition of hidden rows were
all but 1 ms. The engine already skips what the damage cannot reach (ADR-0304), so the hidden
rows cost nothing at raster; they cost at paint.

Which subtrees may a paint leave out, and how does it know without asking every render object
for its bounds?

ADR-0304 decides what the engine does with a scene. Which subtrees a paint may leave out of
one is not decided there, and the walk cannot leave any out without a rule for what stays, by
which value it is decided and what forgets that value, so this record states it. It builds no
section of ADR-0304 and closes none of its bullets in `docs/gaps.md`.

## Decision drivers

- A hover or a caret blink in a long scrolled page costs the visible rows, not the page: under
  1 ms of paint for one changed row among 3 000 on the port above, with one lookup for each
  hidden row. A page of tens of thousands of rows is a lazy list's (`ListView::builder`), which
  bounds build and layout as well.
- The scene is a function of the render tree. ADR-0406 compares a retained scene with its
  recomputation, so what is left out cannot depend on which paints happened before.
- No render object declares ink bounds: a declaration that is too small loses pixels, and the
  recorded display list already knows the extent of what it drew.
- What the scene reads besides pixels (a repaint boundary's slot, a leader, a follower, an
  annotation) stays in the scene whatever the clips are.
- A paint with no fragment clip above it keeps no reach and seals no run it did not seal
  before: what it pays is one cleared slot for each inline child.

## Considered options

1. The paint walk returns each subtree's reach, a parent keeps it per child, and a child whose
   reach a fragment clip hides is left out.
2. A cull rect pushed down before paint, as Blink does: each render object is given the visible
   rect in its own space and skips itself.
3. A repaint boundary inserted by the framework around each child of a scrolled list.
4. Ink bounds computed at layout (Blink's visual overflow, Flutter's `paintBounds`) and tested
   against the clip at paint.
5. The engine's cull alone, as before.
6. A lazy list in place of the column.
7. Every child's chunks stay in the content, and a clean child's chunks are reused without a
   walk of it.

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

- Good, because a hover then repaints one row. With a boundary written by hand around each row
  of the port, a hover took 13 ms in the suite's run against 89 ms.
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

### Option 6: a lazy list

- Good, because rows out of view are not built, laid out or painted: `list_10k_scroll_warm`
  holds a scroll of 10 000 rows at the cost of the rows in view.
- Bad, because it is the application's choice, and a column of eager rows is a valid tree whose
  paint should not cost the rows a clip hides. A scrolled form, a settings page and a table an
  application did not make lazy are such trees.

### Option 7: reuse a clean child's chunks

- Good, because it saves the walk of every clean child, hidden or in view, under a clip or not.
- Good, because a child that stays in the content cannot be missing from it: a reuse that is
  wrong shows a stale picture, where a cull that is wrong shows none.
- Bad, because the hidden rows stay in the content. The composer copies their entries into each
  new content, and the patch and the engine's walk over them grow with the page. The port's
  37 ms is the walk and that composition together and was not split, so how much of it this
  option leaves is not known.
- Bad, because no record decides it. ADR-0304 §2 keeps a chunk's recording when the paint that
  seals it records what it recorded before, and that paint still runs
  (`paint/kept_chunks.rs`). Reuse without the walk needs the rule this record writes for a
  hidden child (which flags say a subtree is clean, and what it pins in the content) and one
  more: where a subtree's entries, effect slots and child slots lie in the previous content.
- Neutral, because it does not exclude option 1: it would serve the clean rows in view and a
  page under no clip, which option 1 does not.

## Decision

Chosen option: 1, because it meets the paint budget with no declaration from a render object and
keeps the scene a function of the tree. Option 2 is the stronger design for a page scrolled far
past a first paint of every row, and it stays open as a later step: it needs the mapped rect the
transform case of this option lacks. Option 7 is not rejected: it is the step for the clean
children this option still walks, no record decides it yet, and it is listed in
[gaps](../gaps.md#a-repaint-walks-every-clean-render-object-that-is-in-view-or-under-no-clip).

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

A run adds the damage extent of its display list. A run whose painter set the canvas transform
outright or read where the canvas is (`Canvas::placement_used`) adds `Unbounded`: its ink may
not move with the node, so no reach is kept for it. A fragment scope closes over the reach inside
it: a rect or rounded-rect clip whose behaviour is not `Clip::None` intersects it, a transform
scope or the node's own transform effect makes a bounded reach `Unbounded`, and a shader mask, a
backdrop filter, an annotated region, a leader and a follower make it `Pinned`. A repaint
boundary child, a child skipped by `skip_paint` or still owing layout, and a paint that read its
anchor are `Pinned`. A sliver with no paint extent is `Nothing`: it becomes visible only through
a layout.

### §2 Only a fragment clip narrows what shows

The walk carries a `Cull` (`Open`, `To(Rect)`, `Shut(apart)`) down to each child: the
intersection of the rect and rounded-rect clip scopes open around it in the content's own
space, or, where they share no point, how far apart they lie. Clips apart hide bounded ink only
when that is more than two of §3's edges, which is as far as their antialiased edges reach
toward each other. Inside a transform scope, under a node's own transform effect and inside a
pinned scope it is `Open`
again. A clip a render object declares as an effect does not narrow it: a composited-layer
update replaces such a clip without a paint, so no paint may depend on it.

The same rule holds for where a parent cuts its runs into chunks, which §3's mark makes depend
on the cull. An update of a node's own effects can bring or take a transform and so open or
close the cull below it, so the paint that serves the update records the chunks below that node
again and keeps none by their place in the previous content.

### §3 A hidden child is never in the content

At a parent with more than one child and a cull that is not `Open`, a child that is not a
repaint boundary is left out when its reach, grown by an `Edge`, shares no point with the cull.
The edge is the pixel the renderer's antialiasing covers around ink: one device pixel, and never
under one logical pixel of the content. The walk carries it down with the cull:

- at a content's root it is a device pixel at the pipeline's pixel ratio;
- inside a transform scope a fragment records it is as much wider as the transform shrinks
  (`Edge::under`: the smaller singular value of the matrix's plane part), and without a measure
  when the matrix is not affine in the plane or flattens it;
- under a node's own transform effect it is without a measure, since a composited-layer update
  replaces that transform without a paint.

Without a measure a clip hides only a subtree that drew nothing. A scale the scene applies above
the content is the one case the walk cannot see (Consequences).

- A child that owes no paint work (`RenderNode::owes_paint_work`: a layout of the node, a mark
  for paint on it or below it, an update of its own layers) and has a kept reach is not walked
  at all.
- Any other child is painted, its reach is kept, and when that reach is hidden the composer
  returns to the mark taken before the child (`Composer::mark`, `Composer::leave_out`,
  `SceneWriter::truncate` in `flui-layer`), which drops the pictures and effect entries the
  child added and keeps each run it drops that nothing else holds as a spare chunk, so the next
  run of the frame records into that run's buffers instead of allocating.

Both paths decide by the kept value, so a scene holds a subtree exactly when its reach meets the
clips, whichever paints came before. A reach is kept relative to the child's paint origin as
four `f32` rounded outward, which lets a scroll move it without a paint; a reach past 4 000 000
logical pixels from the origin is not kept.

A kept reach is a copy of what a paint of the subtree records, and each thing that changes the
recording without a paint mark on the child forgets it:

| What changes | What forgets the reach |
|---|---|
| The child is painted | the walk, before the paint, so a paint that fails leaves none |
| A composited-layer update of a node | `forget_reaches_over`: the node's and every ancestor's, where the update is admitted, on both ways into the scheduler |
| A layout that fails after it laid out descendants | nothing forgets; the poisoned root commits the paint mark a finished layout commits, and the child owes paint work |
| The pixel ratio | `forget_scene`, with every recording |
| A paint pass that fails or unwinds | the pass's scratch is dropped, and every reach with it |

A composited-layer update of a node under a child that is left out has no layer in the content
to patch, and a repaint discards the list of nodes that asked. With the reaches over the node
forgotten, the boundary's repaint walks down to it, the request is spent, and the child is left
out again by the reach that paint returns.

A failed pass drops every reach, not only those of the children it painted: the walk cleared
paint flags and recorded layer requests the commit never applied, and the retry reaches them
only by walking the children again.

### §4 A parent with one child keeps nothing

A single child is either all of what its parent shows or hidden with it, and the decision is
made at the nearest ancestor with several children. The cache
(`ReachCache`, in the pipeline's paint scratch) is a vector indexed by the render tree's slot,
about 30 bytes a slot up to the highest slot a reach was kept for. An entry names its node's
id, so the slot of a node that left the tree answers nothing for the node that took it; the
vector is not pruned.

### Consequences

- Good, because the frame after a hover over one of 3 000 rows takes 0.9 ms on the port
  (37 ms before), and the frame after a filter change that leaves the layout alone takes 1 ms
  (45 ms before).
- Good, because a scene holds fewer chunks: the engine's walk, the damage sort and the recording
  cache see about thirty rows of the 3 000.
- Bad, because the first paint of a page and any change that marks every row still paint every
  row once.
- Bad, because nothing is left out under a transform between the clip and the children, as in a
  scaled or rotated scroll view.
- Bad, because a composited-layer update of a node under a child that is left out is served by
  a repaint of the boundary and a paint of that child, each time, where a patch served it while
  the child was in the content: an opacity animating out of view costs its row's paint a tick.
- Bad, because under a clip a parent's runs around a child that draws nothing are two pictures
  where they were one: the mark taken before each child seals the parent's open run.
- Bad, because a scale below 1 that the scene applies above the content (a transform of a
  boundary above this one, a window whose ratio transform sits above every boundary) is not
  known to a paint. Under one the edge is narrower than a device pixel, a child up to `1/scale`
  units past a clip is left out, and the pixel the clip's antialiased edge shares with it lacks
  the child's part in every frame
  ([gaps](../gaps.md#a-clip-in-a-nodes-own-content-under-an-ancestors-scale-below-1)).
- Bad, because nothing with ink is left out under a transform that is a node's effect
  (`RenderTransform` and the transitions built on it), while the transform is there.
- Bad, because a child that holds anything pinned is walked on every repaint of its boundary: a
  repaint boundary of its own (a spinner, a texture), a child at opacity 0, a leader or a
  follower (a text field's handles), an annotated region, a shader mask, a backdrop filter or
  a paint that reads its anchor. The figures above are of rows that hold none.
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
`a_hidden_repaint_boundary_is_left_out_with_its_layer` (ADR-0442),
`a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view`,
`a_layer_update_below_a_hidden_child_of_a_boundary_is_served_by_a_paint`,
`a_clip_that_does_not_bound_the_children_hides_none_of_them`,
`a_rounded_clip_hides_what_is_outside_it_unless_it_clips_nothing`,
`a_clip_hides_only_what_is_painted_inside_it`, `a_clipped_subtree_reaches_as_far_as_its_clip`,
`a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped`,
`a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out`,
`a_hidden_child_stays_under_a_scope_that_pins_or_moves_it` (§1's scopes),
`a_hidden_group_stays_while_a_child_of_it_is_transparent_or_not_laid_out`,
`a_hidden_child_a_layout_grew_is_painted_again`,
`only_a_parent_of_several_children_leaves_one_out` (§4),
`a_parent_under_no_clip_seals_no_run_for_a_child` (the last driver),
`a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child`,
`a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it`,
`a_child_left_out_at_one_place_is_painted_with_its_effect_at_another`,
`a_pixel_ratio_change_forgets_the_reaches_of_the_old_recordings`,
`ink_within_a_device_pixel_of_a_clip_is_not_left_out`,
`a_layout_that_fails_below_a_hidden_child_still_owes_its_paint`,
`a_paint_that_unwinds_forgets_every_reach`,
`a_transform_effect_that_comes_or_goes_cuts_the_runs_below_it_again` (§2's rule for the cut),
`a_clip_that_is_an_effect_leaves_no_child_out` (§2's effect clip) and
`a_clip_under_a_transform_hides_by_the_device_pixel_there` (§3's edge); the unit tests of
`reach.rs`; and `a_content_truncated_to_a_mark_drops_what_followed_it`,
`a_run_left_out_of_a_content_is_written_as_the_next_run` and
`runs_left_out_of_a_content_are_kept_up_to_the_spare_chunks` in `flui-layer`.
`flui-widgets` holds the widget scenarios: `a_scrolled_column_paints_its_visible_rows_and_matches_its_recomputation`
counts the nodes a scroll frame paints and compares each scene with its recomputation
(ADR-0406), and the perf baselines `replace_one_of_3000_equal_rows` and `sort_3000_equal_rows`
(`crates/flui-widgets/perf/baseline/`) hold `nodes_painted` for one replaced row and for a
re-sort among 3 000 eager rows.
