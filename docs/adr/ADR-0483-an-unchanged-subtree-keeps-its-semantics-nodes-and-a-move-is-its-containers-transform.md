# ADR-0483: An unchanged subtree keeps its semantics nodes, and a move is its container's transform

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-22
- **Supersedes:** [ADR-0168](ADR-0168-descendant-reveal-through-scroll-ancestors.md) "Addressability
  and geometry" for the coordinate space of the reveal rectangle only;
  [ADR-0223](ADR-0223-authored-semantics-regions.md) for the staging of graft anchors and the full
  rebuild a graft falls back to only;
  [ADR-0226](ADR-0226-semantics-reading-order-and-sibling-barriers.md) for the full assembly a graft
  with a changed key or barrier falls back to only;
  [ADR-0227](ADR-0227-collection-membership-and-platform-totals.md) for when a local graft remains
  available beside collection metadata only
- **Superseded-by:** [ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md)
  for §2's clause that a subtree under a sort key keeps no record only
- **Related:** [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md)
  (the pass's scratch memory), [ADR-0407](ADR-0407-an-annotation-names-the-control-it-holds.md) (an
  annotation that joins the control below it)
- **Revised:** 2026-12-31: §2 keeps the node of a row that an edge of the window cuts and tells its
  rect anew, asks nothing of the cache's clip about a row that can be scrolled to, and compares what
  siblings share once; such a row was described again, and each child was compared alone.
  It also keeps a node that a layout went through and left as it was; a laid-out node was described
  again with all it holds beside the change. It takes the children of a node with many in runs of
  sixteen; each was looked at in every pass.
- **Sources:** `flutter/flutter@3.50.4`, `packages/flutter/lib/src/rendering/object.dart:6119-6153`,
  `:6222-6237` and `:6471-6479`, `semantics/semantics.dart:2907-2937`, and its issues
  [#189124](https://github.com/flutter/flutter/issues/189124),
  [#198233](https://github.com/flutter/flutter/issues/198233),
  [#193778](https://github.com/flutter/flutter/issues/193778);
  `chromium/chromium@802b846664fa`, `ui/accessibility/ax_relative_bounds.h:23-59`;
  `androidx/androidx@6640f95471fa`,
  `compose/ui/ui/src/androidMain/kotlin/androidx/compose/ui/platform/AndroidComposeViewAccessibilityDelegateCompat.android.kt:334`
  and `:2658`; `accesskit` 0.25.2, `src/lib.rs:2513-2529` (`Node::transform`, `Node::bounds`);
  `accesskit_consumer` 0.39.3, `src/node.rs:299-345` and `src/filters.rs:54-90`;
  `accesskit_atspi_common` 0.21.2, `src/node.rs:673-684` and `src/adapter.rs:275-293`;
  A. Mokhov, N. Mitchell, S. Peyton Jones, "Build Systems à la Carte", ICFP 2018
  ([doi:10.1145/3236774](https://doi.org/10.1145/3236774))

## Context and problem statement

While a window collects semantics, a frame that scrolls assembles and publishes every semantics
node of the scrolled content, and for a lazy list every node of the window. One frame of a scroll
by 12 pixels, 800 by 900, release build, one core of a desktop CPU, medians of 1 000 frames in
microseconds (`crates/flui-widgets/benches/scroll_frame.rs`):

| Page | Nodes | Frame without semantics | Frame with semantics |
|---|---|---|---|
| A column of 200 rows in a scroll view | 603 | 52 | 792 |
| A lazy list, 14 rows in view | 67 | 23 | 165 |
| The same list beside a static pane of 200 rows | 101 | 392 | 819 |

Three facts of the code cause it:

- A node's `rect` is in window coordinates, so moving content changes every node below it, and the
  diff against the last delivered update finds each of them changed. On Linux the adapter then
  emits one `BoundsChanged` signal for each (`accesskit_atspi_common`).
- A mark re-assembles the whole subtree of the nearest formed ancestor (its anchor), whatever part
  of it changed. A scroll marks the scrollable's annotation and the viewport, so the anchor is
  above the scrollable.
- A lazy list declares a collection, which no partial assembly may touch, so its every scrolled
  frame assembles the whole window.

The question: what may a semantics pass keep from the last one, and where does a move go in the
published tree?

## Decision drivers

- The cost of a frame follows what changed, not what the window holds: a scroll step costs the rows
  that cross an edge.
- The published tree equals the one a full assembly gives. A stale rect or a stale hidden flag sends
  a screen reader to the wrong place, and nobody sees it on screen.
- The adapters receive few nodes, since each has its own cost per node outside the frame.
- One algorithm. The anchor graft and the re-placing of moved subtrees are two partial assemblies
  with their own preconditions, and a full rebuild behind both.
- Bars, on the pages above: at most 150 µs of the frame for the column with semantics on and 90 µs for
  the list; a scrolled frame that brings no row in delivers at most 12 nodes on either page; and the
  render nodes a pass describes do not grow with the static content beside a list.

## Considered options

1. Subtrees kept by the assembly walk, node coordinates relative to the node's container, and a
   move carried by the container's transform
2. Node coordinates relative to the parent semantics node, as Flutter keeps them
3. Publication at an interval while content moves, as Compose does
4. Faster assembly and diff of every node
5. Partial assemblies extended by a third case for scrolling

## Decision

Chosen option: 1, because it is the only one whose work is bounded by the rows that change on all
three pages, and it replaces both partial assemblies instead of adding to them.

### 1. A node has a coordinate space of its own

`SemanticsNode` holds `origin: Offset`, where its space lies in its parent's, and its `rect`,
reveal rect, hit rects and text runs are in its own space. `SemanticsTree::window_origin(id)` adds
the origins up, and every reader that needs window coordinates (a reveal, an agent's hit check, an
inspection) goes through it. The unused `SemanticsNode::transform` is deleted. Publication sets a
non-zero origin as the AccessKit node's `transform`, which AccessKit applies to the node's own
bounds and to its descendants, below the root's device-pixel scale. The root's origin stays zero:
the Web mirror places the root's element at the page's corner and reads no transform there. Below
the root its `placement`, like every other adapter, composes the transforms.

### 2. The walk keeps a subtree nothing changed in, and stops where a change does

Assembly has one form: a walk from the root. `KeptSubtrees`, a table keyed by the render node's
generational id beside the owner, records what a child contributed: the identities of the nodes it
formed, in order, where the space of each lies, whether it bars its earlier siblings, and what the
result was computed from. The next walk takes the nodes from the table, without visiting the subtree,
when all of this holds:

- no render node in the subtree is marked. A pass first finds the marked nodes and the way from the
  root to each (`MarkedPaths`);
- the subtree's root was not laid out since. Its layout generation says so, which every layout
  advances, a leaf's included; its lazy host and its index there are the recorded ones;
- it is walked under the same assembly context: explicit nodes, merging, a reveal ancestor, blocked
  actions;
- its reading rank is the recorded one ([ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md) §3);
- its transform differs from the recorded one by a translation alone;
- each clip above it leaves the same of it. On each axis the clip either moved with the subtree or
  covers its reach, then and now; or the clip misses the reach then and now; or it is empty then and
  now. The reach is what meets the clip: the rects below, down to the next clip that narrows this
  one, and that clip's own rect. A feed's row of cards, wider than the window, thus keeps its nodes.
  The clip of a scroll cache is not asked about a subtree under a node that can scroll to what is in
  it, since it takes nothing from one;
- its nodes are in the arena. A page a modal barrier covered lost them with nothing in it marked.

A subtree that can be scrolled to and that only the paint clip leaves another part of is kept too, when
all its nodes follow the clips: a node without children, whose merged content has an area inside its
unclipped rect, under no clip of the subtree's own. The clip then decides nothing of it but its rect and whether
it is shown. The pass works both out from the unclipped rect the node carries, gives them to the node
in the arena and records the subtree as it is cut now. The records of what lies inside the subtree stay
as they were, so each has the rect it was made with, and a node the arena has cut otherwise is cut
again when such a record is asked. Any other subtree at the edge is walked.

The children that a parent only offsets, and clips nothing of, are all under one transform but for its
translation, one set of clips and one context. The walk compares those with the record of the first of
them. The next ones whose records name the same surroundings are asked only whether the clips take
anything from what they reach, before the move or after it.

A node with 32 children or more has them taken in runs. When a pass keeps, just as they are, the children
in sixteen neighbouring slots, none of which ranks or bars its siblings, it notes what they contributed
together: their nodes, the rect around all they reach and the one around all that is shown of them.
Where the node was neither marked nor laid out since and nothing in the run is marked, the next walk asks
the conditions above once, of the run's first child and of that rect, and then only looks each node up
in the arena. The nodes above and the placing read the run as one. So a scroll goes over the rows of a long
page one by one only where an edge of the window, or of a cache nothing can scroll into, cuts a run, and
once more when the run is whole again. A mark below a node that stands lets go of all its runs, which the
next pass over its children makes anew. A row that shows where it stands in a set, or
that holds a popup, is in no run. A subtree of 32 nodes or more that an edge cuts is walked, down to where
its runs are, since cutting each of its nodes costs more.

A child has a record where its parent has other children. An only child is walked with its parent and
gets one when either of the two is marked or the parent is laid out, and keeps it from then on: another mark is likely to
follow, as in an animation, so from its second frame on a slide keeps all it moves with one lookup
and stops at the node that moved. An only child of more than eight nodes gets none, since its record
would cost each pass as much as the records of its own children do.

A subtree is neither recorded nor taken while something above it needs to see into it: it holds a
fragment that formed no node, or a region at its top; or a transparent lazy item, which
may hand its place to the first node below it, stands above it with no formed node between. An
annotation that gives its name to the only control below it
([ADR-0407](ADR-0407-an-annotation-names-the-control-it-holds.md)) forms that control anew, so a pass
that finds the control among the kept walks again and keeps nothing, and it records none of the
subtrees that hold a control named from above.

A change that is not seen from above stops there. A node that is unmarked and stands where it stood
walks only its children on the way to a mark. If each contributes what it did, the node does too, and
its other children are not even looked up. A child contributes what it did when it has the same nodes
in the same order at the same rects in the window, each still cut by its rect alone if it was, the same part in the sets and tables above, the
same barrier, and the same reach as far as a clip above asks, and when it has not become a control an
annotation above can name. Its new nodes take the places of the
last ones in the arena, under the same ids and parents. Otherwise the node is assembled from all its
children, those walked ahead included. With more than eight children on the way to a mark a node is
assembled at once. Build systems call this early cutoff (Mokhov et al.), and it is what
keeps the promise of
[ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md): a label
changed in a page of 5 000 rows costs what it does in a page of 500.

The kept nodes stay in the arena under their ids, with their handlers and their mirrors. A walked
node is formed anew, as today. Records are staged with the pass and join the table when it commits.
The records of the nodes marked for the pass leave it then, those no walk came to among them: an
excluded panel hides a mark from the walk, and the pass that shows the panel again finds no record from
before the change.
The table is taken out for the time the arena changes, so a panic there leaves none and the next
pass walks everything, and it is emptied when semantics is turned off or the owner is replaced.

A layout goes through every node between what changed and the nearest box whose size does not depend on it,
and leaves most of them as they were. While the layouts since the last pass went through at most 64 nodes
in all (`MOST_LAID_OUT`) and none failed, the pass is told which ones, and a laid-out node is not a marked one:
it may stand like a node above a mark. It has to form nothing itself and to author no region, and to be as
it was when a pass last described it (`Arrangement`): at the same rect, with the same children in the same
order, each where it stood. The place comes from there and not from the record of the child, since a child
that was kept while it moved has its old one. Each child has to be under the surroundings its own record names
and either to have kept its layout or to lead to a change itself. An only child of more than eight nodes has
no record, so the arrangement holds its surroundings too. A pass notes the arrangement of the laid-out nodes
it describes, so the first change of a label describes the column around it and the next ones do not. A
laid-out node that forms something is described again, and what it holds is asked in turn.

One tolerance, 2⁻²⁰ of a logical pixel, decides whether two edges meet, whether a clip leaves
anything of a rect, and whether a node moved. The walk and the table compare with the same one, so
rounding does not make them disagree. A clip above a subtree that did not move is compared exactly: it
was not computed another way, and one a little wider may begin to show a node it hid.

### 3. A mark says that something changed, not what

The walk reads every transform on its way down, so a node that only moved needs no treatment of its
own: `RenderUpdateImpact::SEMANTICS_GEOMETRY`, `mark_needs_semantics_geometry`, the dirty set behind
them and the placement anchors are deleted, and their users report `SEMANTICS`. So are the anchor
graft, its containment table and `SemanticsPlan::Graft`.

The mark is owed by whoever changes what a description reads, in the frame that changes it: a walk of
the whole tree no longer hides a missing one. A render object's own fields change through its
setters, which report `SEMANTICS`. Shared state marks its reader where it is written. The one that
layout writes is a `ScrollPosition`, whose listeners hear of new extents only after the frame, so it
marks the node that describes it at once (`ScrollPosition::invalidate_semantics_of`), and the
semantics phase takes the marks that layout and paint raised before it.

### 4. A move goes to the outermost node it moves whole

Each child that was a child of the same node in the last tree says where that node's space would
have to lie for the child to have stayed put in it: where the child is in the window now, less where
it was in the node's space. The answer most children give is the node's place. Rows that scrolled
together all give one answer, whichever frames they were recorded in and whether they were kept or
walked. A child that moved otherwise (a pinned header among rows) gets the difference in its own
origin. Without a majority the last answer the count leaves standing is taken, which can cost a
changed node and never a wrong one. A node no child speaks for keeps the origin it had, and a new
one starts at its parent's.

Positions come from the record, not from the last frame's position, so rounding does not add up. A
scrollable's step is its own node, which changes anyway since it publishes the scroll position; a
sliding page is its route's node.

### 5. Collections are reconciled over kept nodes

`reconcile_collections` gives a kept subtree that declares a position, a set or a table the scopes of
its place. If they are the recorded ones, its nodes stand and what it withholds from the totals above
is repeated from the record. If not, the pass walks again with no table. The record holds what a
subtree declared, not what reconciliation left of it.

### 6. A reshaped tree publishes what changed

An incremental update may add nodes, remove them and change children lists. It resolves focus and
relations against the tree the adapter holds once the update is applied, so a node it adds can take
the focus or name another. A node the root does not reach is not sent, and the mirror forgets every
node and text run no list names any more, with what lies below it: put back unchanged, it is new to the
adapter.
A node put in the place of another under an identity of its own is named by a list, so the node that
has the list is published with it.
The full publish, which validates the rooted shape, stays for a tree with an edge its own operations
did not make, an unaddressable node or an aliased identity, for a changed root, and for a new
adapter.

### 7. A row that comes into reach is sent

AccessKit leaves out the children past the edge of a node that clips, except the first past each
edge. It judges that on every read, but tells an adapter only of nodes whose own data changed. The
AT-SPI adapter registers a node with the desktop when it is told that the node is no longer left out
(`accesskit_atspi_common`, `adapter.rs:275-293`). A row the step brings into reach has not changed in
its container's space, so it would be listed and never registered.

Before publication, the owner goes over the children of each changed node, and over those among which a
changed one lies elsewhere than the adapter has it, and finds the ones that came into reach or left it.
A node that stopped clipping is one of these: all its children are in reach. A label that changes in
a row of a long list, in the window or hidden past its edge, moves nothing and costs no look at the
rows beside it. The root counts as a node a reader sees whatever it says of itself, since an unnamed one
is published as the window: under a list a reader looks through, its rows are the root's.

A child that came into reach or left it is published with `is_page_breaking_object`, and without it
the next time. No adapter reads the flag, so the node's data differs from what the adapter has, which
is the only way AccessKit's model has to tell of it, and nothing a reader sees of the node does. A step
of the bounds too small to see is no such change: the AT-SPI and Android adapters truncate a width, and
the agent rounds it out, so either direction is a pixel to one of them. A child too close to the edge
to be sure of is sent each time. What was told is recorded once the update is delivered, to a new
adapter too, so one that failed is told of the same rows again.

### What a frame costs after it

The frames of the table above, and of a lazy list whose rows are shelves of twelve cards that scroll
on their own. Each number is the median over six runs, three for the shelves, that alternated with the
code before:

| Page | Without semantics | With semantics, before | With semantics, now |
|---|---|---|---|
| A column of 200 rows | 52 | 792 | 130 |
| A lazy list | 23 | 165 | 84 |
| The list beside a pane of 200 rows | 392 | 819 | 484 |
| A lazy list of shelves | 35 | 477 | 130 |

The runs of the lazy list lie between 68 and 112: the ones above the bar of 90 are those in which
the frame without semantics took 36 to 41 as well. What the pane adds is its own painting, which a
scroll beside it repeats with semantics off too.

What the assembly and the publication take of a frame that scrolls rows of three texts by 3 pixels, in
millions of instructions over four frames, release build, as callgrind counts them
(`perf_a_row_that_only_moved_costs_the_semantics_walk_no_allocation`), before and after §2 kept the
rows at the edges and compared what siblings share once:

| Page | Semantics, before | Semantics, now | Whole frames, before | Whole frames, now |
|---|---|---|---|---|
| A column of 200 rows | 6.04 | 4.96 | 7.87 | 6.78 |
| A lazy list | 2.28 | 1.08 | 3.18 | 1.97 |

### Consequences

- Good, because a scroll costs the rows that cross an edge, plus one lookup for each row the walk
  passes over.
- Good, because every other frame with semantics on gains the same: a hover in a window with a list
  no longer assembles the window, and a changed label costs the same whatever stands beside it.
- Good, because the adapters are handed the scrollable and the rows at its edges, not every row.
- Bad, because a change that is seen from above describes its ancestors again and looks each of their
  other children up, which takes 0.3 µs a child.
- Bad, because the table holds about 200 bytes for each child it records.
- Bad, because a scrolled eager page still pays something for every row: for a column of 2 000 rows the
  assembly takes 1.0 million instructions a frame and the flush, which looks for rows that came into
  reach (§7), 2.8 million. A lazy list has no such rows.
- Bad, because a list whose item count changes walks the window once, since every row's position is
  held to the count.
- Neutral, because on Linux a row that only moved emits no `BoundsChanged` of its own: its container
  does. A client that asks for the extents of the row gets the new ones, since the adapter composes
  the transforms when asked.
- Neutral, because a node's published bounds are no longer window coordinates. A reader of raw
  AccessKit nodes composes the transforms, as AccessKit asks.

### Confirmation

- In debug builds with the `testing` feature every pass is followed by an assembly without the table,
  and the two trees are compared in window coordinates: a difference panics and names the node. Every
  test in the workspace that turns semantics on runs it, but for the perf scenarios that count the
  heap, which count a frame's own work.
- `crates/flui-rendering/tests/kept_semantics.rs` and, for the clips above a subtree,
  `kept_under_clips.rs` hold a case for each condition of §2, with the count of described render
  nodes or what is left of a cut one, and each fails with its condition removed.
  `perf_scaling_a_semantics_change_inside_a_boundary_costs_the_same_on_any_tree_size`
  (`crates/flui-rendering/tests/perf.rs`) holds the heap use of a label change to one number on both
  sizes and, where instructions are counted, those to within 5%.
- `crates/flui-rendering/tests/described_scroll_position.rs` publishes what a layout commits to a scroll
  position in the frame of that layout, and a write although a listener of it panics.
- `crates/flui-widgets/tests/perf.rs` holds the described and delivered nodes of a scrolled frame of
  the three pages and of a feed of card rows to a baseline file, and the heap use of the column and
  the list, where a row that only moved asks for nothing; `benches/scroll_frame.rs` measures the times.
- `crates/flui-semantics/tests/moved_content.rs` feeds each incremental update that reshapes the
  tree to `accesskit_consumer::Tree` and compares it with a full one. A handler that registers nodes
  as the AT-SPI adapter does holds exactly the nodes the filter leaves in, after each step of a
  scroll.

## Pros and cons of the options

### 1. Kept subtrees, container coordinates, one transform

- Good, because assembly and publication are both bounded by the change.
- Good, because Chromium has the same shape for the same reason: bounds relative to an offset
  container, so that a scroll does not send its descendants again.
- Bad, because the conditions of §2 are exact rules about what a subtree's nodes depend on, and a
  missing one shows up as a stale node. The comparison above is what holds them.

### 2. Coordinates relative to the parent semantics node

- Good, because a moved node carries its descendants with it.
- Good, because Flutter ships it, and stops the walk at a child whose size and hidden flag are the
  ones of the last pass (`rendering/object.dart:6222-6237`).
- Bad, because that comparison is not what the subtree depends on. Its tracker records nested
  boundaries frozen by a scroll (#198233) and a hidden flag that outlives the sheet that caused it
  (#193778). §2 compares the reach of the subtree with each clip instead.
- Bad, because the rows of a scrolled column are all direct children of the scrollable's node, so each
  of them still changes.

### 3. Publication at an interval

- Good, because it is a few lines, and Compose for Android ships it: 100 ms between updates while
  content moves.
- Bad, because the frame that does publish costs as much as before, so the slowest frames stay.
- Bad, because a screen reader's focus ring lags the content it frames.

### 4. Faster assembly and diff

- Good, because it helps the first frame too, and it stays possible under option 1.
- Bad, because the cost keeps growing with the window, and the adapters still receive every node.

### 5. A third partial assembly for scrolling

- Good, because the change is local to the scrollable's marks.
- Bad, because a lazy list changes its rows every few frames, and those frames would still assemble
  the window.
- Bad, because the preconditions of three partial assemblies and a rebuild have to agree.
