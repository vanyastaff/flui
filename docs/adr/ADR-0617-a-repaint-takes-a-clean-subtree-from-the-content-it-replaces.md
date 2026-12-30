# ADR-0617: A repaint takes a clean subtree from the content it replaces

- **Status:** Proposed (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §2 (what keeps a chunk, whose flags this record reads for a whole subtree),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (the reach kept of a child, and option 6, which this record decides),
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  (a retained result equals its recomputation)
- **Sources:** Flutter 3.50.4, `packages/flutter/lib/src/rendering/object.dart:250-268`
  (`PaintingContext.paintChild` paints every child that is no repaint boundary) and `:3344-3362`
  (`markNeedsPaint` walks up to the boundary);
  [`gpui-ce` 0.3.3 `view.rs`](https://docs.rs/gpui-ce/0.3.3/src/gpui/view.rs.html) (a view its author marks as cached
  replays the range of the scene its last paint wrote);
  [Chromium at `980f63ea`, `SubsequenceRecorder.h`](https://crrev.com/980f63ea8f6c7b647e6cdd7e773903fc536ec1a5/third_party/WebKit/Source/platform/graphics/paint/SubsequenceRecorder.h)
  (a run of display items of a paint layer is copied while its client says that nothing in it was
  invalidated)

## Context and problem statement

A mark for paint walks up to the nearest repaint boundary, and the boundary's paint walks down again:
it runs the paint of every render object in it that a clip does not hide. The chunks of the ones that
owe nothing keep their recordings (ADR-0304 §2), so the engine does no work for them, but the walk
does: it records each run, compares or drops it, and appends the chunk it had. Hovering down a list
of 300 rows changes two rows a frame and paints the thirty in view. That is half of the instructions
of the frame.

An author avoids it with a repaint boundary around each row, which costs a scene node, a record and a
publication for each, and which the author has to know about.

When may a repaint keep the entries of a subtree without a walk of it, and where does it find them?

## Decision drivers

- A repaint costs what changed. A row in view that owes nothing costs what a hidden one does: a
  lookup, and one reference count for each chunk.
- The scene is the one a walk of the whole tree leaves, whatever the frames before were (ADR-0406).
- Anything not known to be the same is walked.
- A frame that can keep nothing (a scroll, a resize, a first paint) gets no dearer and allocates nothing for it.
- The application's author does nothing for it.

## Considered options

1. The record of a content lists where the subtree of each child lies in it, and the next paint copies
   the entries of a clean one.
2. Every node is walked, and the walk is made cheaper.
3. The framework puts a repaint boundary around each child of a scrolled list.
4. A widget an author wraps a subtree in, as GPUI has it with `cached`.
5. Each render object keeps the entries of its own subtree.

## Decision

Chosen option: 1, because the flags that answer for it exist, the list has the lifetime of the content
it describes, and a frame that can keep nothing has none.

### §1 When a subtree is taken

A child is taken when all of this holds:

1. it is painted under a clip, by a parent of several children: those are the children of which the walk
   keeps a reach (ADR-0490 §3);
2. it owes no paint work (`RenderNode::owes_paint_work`): no mark for paint of its own or of anything
   below it up to the next boundary, no layout, no layer update;
3. it is placed as before (ADR-0304 §2): no ancestor in the boundary laid out, changed itself or read
   its anchor, and this is its first paint in the content;
4. the reach kept of it stands and a measure answers for it (`Look::Stands`): nothing forgot it, and the
   subtree holds no repaint boundary, no transform of a child, no paint that panicked, read its anchor
   or read back what it drew;
5. the content being replaced may lend chunks: the pass before committed, the record is not stale and no
   take-back spent its flags (ADR-0304 §2, ADR-0490 §7);
6. the list of that content holds the child, and all its entries are chunks of the scene's lineage.

Anything else is walked, and the children inside it are asked in turn.

### §2 Where its entries are

`SubtreeRuns` is committed with the content it describes, beside its record: for each child of
1. above, the position of its first entry, and how many there are where those say all a walk of the child
would. They do not where one of them is no chunk, or where the reach kept of the child does not tell which
part of it showed. The list is filled as the walk ends each child, so a child's run follows those of the
children inside it. What a clip leaves out of the content leaves the list by the same truncation. So
a run cannot name an entry of another content, and no generation has to be compared.

**A content has a list only where its paint can expect a next one like it:** where the first child asked is placed
as before. A first paint, a scroll and a resize place that child anew, so they file nothing and allocate nothing.
A change that repeats, as hovering, typing and animating do, has a list from its first frame and takes from its
second on.

A repaint reads the list with a cursor, in the order it was written. A child that is not there ends the
reading: the rest of the content is walked. A child that is taken brings the runs inside it into the new
list, moved to where its entries stand now, so a change of one part of it in the next frame finds the
others. A child that is found and cannot be taken, for a
layer in one part of it, puts the cursor back before the runs inside it, and they are asked in turn: a run is
read once, and once more for each such child around it.

What the parent learns of a taken child is what the walk told it: its kept reach, which is what showed of it.

### §3 What can change a subtree's entries, and what stops the reuse

| What changes | Why the entries are the same, or what walks |
|---|---|
| Its state, or that of anything below | the mark walks up through the child: 2 |
| Its size or its place in its parent | layout sets the parent's bit: 3 |
| The offset, the clip or the scope its parent's paint puts it under | the parent changed itself: 3 |
| A clip or an effect of an ancestor, by a layer update | the update is of the ancestor's entry. One that brings or takes a transform or a filter is no clean paint below it: 3 |
| Its place in the window | an entry is in the space of its content, and what a painter reads of the window is its anchor: 4 |
| The device pixel ratio | every record is dropped: no content to take from |
| Snapping to the pixel grid | the engine snaps when it draws, not the recording |
| The order of children, a child added or removed | the parent laid out: 3 |
| A subtree that moved here by its key | its root is marked, so the children inside have a changed ancestor: 2 and 3. The list is the content's, so what the old place recorded is not found: 6 |
| A child painted twice | the second paint is not placed as before: 3 |
| Fonts, text scale, text direction | the first marks each node that asked for text, the others are properties of a node: 2 |
| A picture of a video, a texture, a decoded image | the chunk names the texture, whose frame publishes itself; a new image is a new property: 2 |
| A native view | the chunk names the view, as when its painter is walked: the engine asks it anew each frame |
| A 3D or mesh surface, an opacity, a filter, a leader, a follower, an annotation | an effect: 6 |
| Semantics, hit tests | read from the render tree. The order children were painted in is kept until a node is painted again, as for a hidden child |
| A layer update of a node below | the reaches over the node are forgotten: 4. The update itself is of an effect: 6 |
| A paint that panicked | 4 |
| A lost device | the lineage is new: 6 |

A render object that draws something else without a mark shows what it drew before. That is so today when no
mark walked through it (ADR-0304 §2), and now it is so when one walked through its sibling.

### §4 What an author no longer does

In Flutter 3.50.4 `PaintingContext.paintChild` paints every child that is no repaint boundary, so one
changed row paints all the rows in view, and the advice is a `RepaintBoundary` around each. Here a row
of plain drawing needs none. A row with an animated layer of its own still gains by one: the boundary
keeps its frames out of the list.

### Consequences

- Good, because hovering down a list of 300 rows takes 1.98 million instructions in place of 3.81, moving the hover by a row of the table of a dashboard 1.29 in place of 1.86, and scrolling 10 000 rows by a screen 0.3 % more.
- Good, because the engine sees the same chunks in the same order: nothing below the paint changes.
- Bad, because the owner keeps, for a content repainted again and again, 24 bytes for each child under its
  clips that has siblings and is walked or taken: 0.7 KB for the list of 300 rows, 2.9 KB for the dashboard. The list
  that describes the content on screen and the one the next repaint fills are allocated once and change places.
  A content whose first child stays where it was files a list though nothing in it can be taken: scrolling the
  dashboard by a screen allocates 6.2 KB more, once, and paints as many nodes as before.
- Bad, because a missing mark shows in more cases than it did.
- Neutral, because a subtree with a layer, a boundary or an anchor in it is walked, and so is every
  child under no clip. [gaps](../gaps.md#a-repaint-walks-the-clean-render-objects-under-no-clip-and-those-that-hold-a-layer)
  lists them.

### Confirmation

- `a_retained_scene_is_a_fresh_one_after_random_edits` (`crates/flui-rendering/tests/random_edits.rs`):
  1 000 random trees under 14 rounds of random edits, moves between parents included. Each frame shows what
  a fresh owner's of the same tree does, and the scene at rest is the fresh one's; and the runs take
  thousands of subtrees.
- `crates/flui-rendering/tests/taken_subtrees.rs`: what is walked and what is not, case by case.
- `a_repeated_repaint_reuses_its_list_of_subtrees` (`crates/flui-rendering/tests/transform_allocations.rs`): the list costs no allocation once it is there.
- `FLUI_TEST_RECOMPUTE=1` over the widget suites (`weekly.yml`).
- `hover_300_rows` of `crates/flui-widgets/perf` holds the instructions.

## Pros and cons of the options

### 1. A list with the content

- Good, because it is one push for each child a walk ends, only where a change repeats, and dropped with the content.
- Good, because each condition is a flag the walk reads already.
- Bad, because the entries are copied for each repaint: a reference count each.

### 2. A cheaper walk

- Good, because it helps every frame.
- Bad, because a node costs about 275 instructions of recording, scope and seal, and removing one step of
  them won 0.3 % each time it was tried.

### 3. A boundary around each row

- Good, because it needs no new rule.
- Bad, because each is a node of the scene, a record and a publication, and a list that scrolls places
  every one.
- Bad, because it helps lists alone.

### 4. A widget that caches

- Good, because the author says what is worth keeping.
- Bad, because the author has to know, and a view cached by a key that misses an input shows a stale
  picture. Here the marks say it.

### 5. Entries kept by each render object

- Good, because a child finds its own without a list.
- Bad, because every level holds its descendants' entries again, and what the content dropped has to be
  told to each of them.
