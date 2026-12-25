# ADR-0442: A paint leaves out a hidden repaint boundary past a cache extent

- **Status:** Superseded (2026-12-23)
- **Date:** 2026-12-13
- **Supersedes:** [ADR-0411](ADR-0411-a-paint-leaves-out-the-subtrees-its-clips-hide.md) §1's
  "A repaint boundary child ... `Pinned`", §3's "that is not a repaint boundary", and the
  Consequences bullet on a child that holds a repaint boundary of its own.
- **Superseded-by:** [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  whole: §1 and §2 are its §6, §3 its §7.
- **Related:** [ADR-0441](ADR-0441-a-viewport-is-a-repaint-boundary.md) (a viewport is a repaint
  boundary), [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) (a
  repaint boundary keeps its slot),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (the
  retained scene), [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation)
- **Sources:** `flutter/flutter@ae9b586f` (3.50.1)
  `packages/flutter/lib/src/rendering/viewport.dart` (`RenderAbstractViewport.defaultCacheExtent`
  is 250) and `packages/flutter/lib/src/rendering/object.dart` (`PaintingContext.paintChild`
  places every repaint boundary child it reaches; Flutter culls no child under a clip)

## Context and problem statement

ADR-0411 leaves a child out of its parent's content when a clip hides its ink, at one lookup. A
repaint boundary was the exception: its content lives in its own slot, so a parent placed it and
reported its reach as `Pinned`, and a row that held one was walked on every repaint of the column.
ADR-0441 made every viewport a repaint boundary, which turned each row that holds a scroll view (a
carousel, a code block, a table cell that scrolls) into such a row.

The scroll contract of `flui-widgets` shows it: a column of 200 rows of 20 px, each over a viewport,
scrolled under a window that shows 11. With viewports as boundaries and pinned, a scroll frame
painted 2 003 render objects, every row's frame and slot; with plain rows it painted 39.

Can a hidden row that holds a repaint boundary be left out like any other, without the scene
depending on which paints came before?

## Decision drivers

- A row a clip hides costs a lookup whatever it holds (ADR-0411's driver), a repaint boundary
  included.
- A row about to scroll in shows at once: the rows a lazy list lays out ahead of a scroll have their
  layers in the scene before they show, as Flutter's cache extent intends.
- The scene stays a function of the render tree and the clips (ADR-0406): whether a boundary is
  placed follows from where its content reaches now, not from where it reached when last painted.
- A change inside a boundary that is out of the scene is not lost.

## Considered options

1. A parent places a boundary by its content's reach, grown by a viewport's cache extent.
2. A parent places a boundary by its content's reach, with no margin.
3. A boundary stays pinned, and only its slot is skipped.

## Decision

Chosen option: 1, because it leaves the far rows out at one lookup and keeps the near ones in the
scene, painted, as a lazy list needs.

### §1 A hidden repaint boundary is left out

Each committed boundary record keeps the reach of its content in its own space
(`BoundaryRecord::reach`), and a patch keeps it. Placing a boundary serves it first, so its reach
is the one this pass leaves (a repaint's staged content, else the committed record's), moves it by
the placement and returns it to the parent in place of `Pinned`. When that reach is hidden by the
cull, the pass takes back what serving it did (`Composer::take_back`): its publishes, placements and
staged records, and those of every boundary its fresh content slotted, which are served no longer.
The boundary is not slotted, keeps no record and no retained layer once the pass commits, and loses
the scheduler's boundary flag, so a mark for paint inside it walks on to the boundary above, whose
next paint reaches it again. A later placement in the same pass that shows it serves it again, and
paints it again when the first serve spent its paint flags. A row that slotted a boundary its clips
let show reports `Pinned`, as before.

### §2 A boundary reaches a cache extent past its ink

The reach a placement returns is grown by `KEPT_BOUNDARY_MARGIN`, 250 units, a viewport's default
cache extent. A boundary within that of the clips is placed and keeps its layer; a row is hidden
only past it.

### §3 A placement follows the reach as it is

A parent places a boundary by the reach its record kept, and keeps that placement until it is
painted again. Four things keep the two equal:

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

- Good, because a scroll frame over the 200 rows that each hold a viewport paints 507, 377 and 325
  render objects at the contract's three offsets, from 2 003: the rows in view and those within the
  cache extent, whatever the column's length.
- Good, because the boundaries out of the scene hold no retained layer: memory follows what is near
  the view, not what was once painted.
- Bad, because a row that scrolls in from past the cache extent, in a fling faster than 250 units a
  frame, is painted fresh where its layer could have been reused.
- Bad, because the rows within the cache extent are walked and their slots placed on every repaint
  of the column: 13 rows of 20 units on each side in the contract.
- Bad, because a boundary that is served and then found hidden pays its paint once for nothing; §3
  repaints a content one frame later than the change that moved a boundary's reach.
- Neutral, because hit testing and semantics do not read the scene's slots and see the rows as
  before.

### Confirmation

Tests of `flui-rendering` (`tests/paint_reach.rs`, run by `paint_matrix`):
`a_hidden_repaint_boundary_is_left_out_with_its_layer` (§1, §2),
`a_change_inside_a_hidden_repaint_boundary_is_painted_by_the_parent` (§1),
`a_boundary_left_out_at_one_place_is_placed_at_another` (§1's later placement, and §3's chunks),
`a_row_whose_boundary_moved_its_ink_is_walked_again` (§3's kept reaches),
`a_boundary_whose_ink_leaves_the_clip_is_left_out_by_the_next_frame` (§3),
`a_boundary_that_changes_with_its_parent_is_placed_by_its_new_reach` (§3),
`a_hidden_row_that_holds_a_repaint_boundary_is_left_out_whole`, and
`a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it`. Each compares the scene with a
first paint under the same scroll. In `flui-widgets`,
`a_scrolled_column_paints_its_visible_rows_and_matches_its_recomputation` holds the counts above and
the scene to its recomputation at every offset.

## Pros and cons of the options

### 1. Placed by reach, grown by a cache extent

- Good, because the near rows' layers are ready before they show, so a scroll of a few rows reuses
  them (`list_10k_scroll_one_screen` paints 134 render objects, as before).
- Bad, because the margin is a constant of the paint, not each viewport's own cache extent.

### 2. Placed by reach, with no margin

- Good, because the fewest rows are walked.
- Bad, because every row that scrolls in is painted fresh: `list_10k_scroll_one_screen` painted 170
  render objects where it painted 134, with more allocations.

### 3. Pinned, with the slot skipped

- Good, because no placement depends on a reach.
- Bad, because the row is still walked down to the boundary on every repaint, which is the cost this
  record removes, and the retained layers of every row ever shown stay in memory.

## More information

Revisit when a viewport's own cache extent reaches the paint: the margin could then be the extent
of the viewport the boundary scrolls in.
