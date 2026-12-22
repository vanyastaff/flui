# ADR-0483: An unchanged subtree keeps its semantics nodes, and a move is its container's transform

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-22
- **Related:** [ADR-0168](ADR-0168-descendant-reveal-through-scroll-ancestors.md) (the unclipped
  geometry a reveal reads), [ADR-0223](ADR-0223-authored-semantics-regions.md) (identities and
  handler custody across a pass), [ADR-0226](ADR-0226-semantics-reading-order-and-sibling-barriers.md)
  (sort keys and barriers), [ADR-0227](ADR-0227-collection-membership-and-platform-totals.md) (set
  positions and totals), [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md)
  (the pass's scratch memory), [ADR-0407](ADR-0407-an-annotation-names-the-control-it-holds.md) (an
  annotation that joins the control below it)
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
  `accesskit_atspi_common` 0.21.2, `src/node.rs:673-684` and `src/adapter.rs:275-293`

## Context and problem statement

While a window collects semantics, a frame that scrolls assembles and publishes every semantics
node of the scrolled content, and for a lazy list every node of the window. One frame of a scroll
by 12 pixels, 800 by 900, release build, desktop CPU, medians in microseconds:

| Page | Nodes | Frame without semantics | Frame with semantics | Of it, assembly and arena | Of it, publication |
|---|---|---|---|---|---|
| A column of 200 rows in a scroll view | 603 | 63 | 1 684 | 729 | 760 |
| A lazy list, 14 rows in view | 67 | 36 | 227 | 82 | 83 |
| The same list beside a static pane of 200 rows | 101 | 553 | 1 058 | 466 | 95 |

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

### 2. The walk keeps a subtree nothing changed in

Assembly has one form: a walk from the root. `KeptSubtrees`, a table keyed by the render node's
generational id beside the owner, records what a child of a branching render node contributed: the
identities of the nodes it formed, in order, where the space of each lies, whether it bars its
earlier siblings, and what the result was computed from. The next walk takes the nodes from the
table, without visiting the subtree, when all of this holds:

- no render node in the subtree was marked since the record. A pass first removes the records of
  each marked node and of its ancestors;
- the subtree's root was not laid out since. Its layout generation says so, which every layout
  advances, a leaf's included; its lazy host and its index there are the recorded ones;
- it is walked under the same assembly context: explicit nodes, merging, a reveal ancestor, a control
  that would take its name, blocked actions;
- its transform differs from the recorded one by a translation alone;
- each clip above it leaves the same of it. On each axis the clip either moved with the subtree or
  covers its reach, then and now; or the clip misses the reach then and now; or it is empty then and
  now. The reach is what meets the clip: the rects below, down to the next clip that narrows this
  one, and that clip's own rect. A feed's row of cards, wider than the window, thus keeps its nodes;
- its nodes are in the arena. A page a modal barrier covered lost them with nothing in it marked.

A subtree is neither recorded nor taken while something above it may change its nodes or needs to
see into it: it holds a fragment that formed no node, a sort key, or a region at its top; or a
transparent lazy item or an annotation that may join its only control stands above it with no
formed node between.

The kept nodes stay in the arena under their ids, with their handlers and their mirrors. A walked
node is formed anew, as today. Records are staged with the pass and join the table when it commits.
The table is taken out for the time the arena changes, so a panic there leaves none and the next
pass walks everything, and it is emptied when semantics is turned off or the owner is replaced.

One tolerance, 2⁻²⁰ of a logical pixel, decides whether two edges meet, whether a clip leaves
anything of a rect, and whether a node moved. The walk and the table compare with the same one, so
rounding does not make them disagree.

### 3. A mark says that something changed, not what

The walk reads every transform on its way down, so a node that only moved needs no treatment of its
own: `RenderUpdateImpact::SEMANTICS_GEOMETRY`, `mark_needs_semantics_geometry`, the dirty set behind
them and the placement anchors are deleted, and their users report `SEMANTICS`. So are the anchor
graft, its containment table and `SemanticsPlan::Graft`.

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
the focus or name another, and the mirror forgets every node and text run no list names any more.
The full publish, which validates the rooted shape, stays for a tree with an edge its own operations
did not make, an unaddressable node or an aliased identity, for a changed root, and for a new
adapter.

### 7. A row that comes into reach is sent

AccessKit leaves out the children past the edge of a node that clips, except the first past each
edge. It judges that on every read, but tells an adapter only of nodes whose own data changed. The
AT-SPI adapter registers a node with the desktop when it is told that the node is no longer left out
(`accesskit_atspi_common`, `adapter.rs:275-293`). A row the step brings into reach has not changed in
its container's space, so it would be listed and never registered.

Before publication, the owner goes over the children of each clipping node something changed in and
finds those that came into reach or left it. Such a child publishes its transform 2⁻²⁰ of a pixel
away from the last one: a change of its data that no reader sees, and the only kind AccessKit's
model has for this. A child too close to the edge to be sure of is sent each time.

### Consequences

- Good, because a scroll costs the rows that cross an edge, plus one lookup for each row the walk
  passes over.
- Good, because every other frame with semantics on gains the same: a hover in a window with a list
  no longer assembles the window.
- Good, because the adapters are handed the scrollable and the rows at its edges, not every row.
- Bad, because the walk always starts at the root, so a mark deep in the tree describes its ancestors
  again.
- Bad, because the table holds about 200 bytes for each child of a branching render node.
- Bad, because an eager page still pays a lookup per row: 10 000 rows cost about a millisecond. A
  lazy list has no such rows.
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
  test in the workspace that turns semantics on runs it.
- `crates/flui-rendering/tests/semantics_assembly.rs` holds one case for each condition of §2, with
  the count of described render nodes, and each fails with its condition removed.
- `crates/flui-widgets/tests/perf.rs` holds the described and delivered nodes of a scrolled frame of
  the three pages and of a feed of card rows, and `benches/scroll_frame.rs` measures the times.
- `crates/flui-semantics/tests/incremental_flush.rs` feeds each incremental update that reshapes the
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
