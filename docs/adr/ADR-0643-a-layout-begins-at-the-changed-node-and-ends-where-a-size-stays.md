# ADR-0643: A layout begins at the changed render object and ends at the first one whose size stays

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0642](ADR-0642-a-render-object-that-changed-is-painted-alone-and-its-chunks-are-replaced-in-place.md)
  (the paint this hands a small part to),
  [ADR-0433](ADR-0433-a-live-baseline-read-is-a-layout-dependency-of-its-reader.md) (a line is a
  dependency of its reader),
  [ADR-0252](ADR-0252-layout-walk-leases-nodes-on-demand.md) (the walk this starts lower)
- **Sources:** the trees of Taffy, Morphorm, Rune and Exact, read for the algorithms; the numbers are
  FLUI's own

## Context and problem statement

A counter in a row of a list goes from 41 to 42. Its text asks for a layout, and the mark climbs to
the nearest relayout boundary: a box whose size its parent fixed, or the root. Here that is the column
of 3000 rows, which asks each of them, finds each as it was, and places each where it stood. Then it
is painted from there. The frame costs 1.5 ms, of which the text needs 15 µs.

The mark has to climb, since before the layout nobody knows which sizes stay. What the climb marks
need not be laid out from the top. How does a layout cost what changed its size?

## Decision drivers

- One way to write a render object: a parent says nothing about what it reads of a child.
- The result is that of a layout of the whole boundary, in every case.
- Nothing is kept per node that a change could forget to clear.
- A page that changes everywhere costs what it did.

## Considered options

1. Lay out from the changed render object up, and end where a size stays.
2. Mark no further than the changed one, and let a changed size mark the parent in a later batch.
3. More relayout boundaries: a parent promises that it does not depend on a child's size.
4. A cache of several sizes a node, as Taffy has.

## Decision

Chosen option: 1.

### §1 Where a layout begins

The scheduler keeps, beside the queue of boundaries, the render objects that asked
(`LayoutOrigins`), up to 16 a batch. Before the batch lays out its boundaries, each of them is laid out
alone under the constraints it has, shallowest first (`pipeline/owner/layout_from_origins.rs`).
Where its size comes out as it was, all that its parent took from it stands, and so does every layout
above: the marks up to the boundary are taken off and the batch passes the boundary by. Where the size
is another, the parent is laid out the same way.

The boundary stays the end of the climb, and what it does is what it did: it is laid out when a change
reaches it, and when §3 refuses. A render object laid out on the way is served from what it holds when
the boundary comes to it, so the climb is not paid twice, unless the boundary gives it other
constraints.

### §2 What a parent reads besides the size

Each such read leaves a flag on every box it went through, and a climb begins above the flagged boxes it
would pass whatever their size:

- **A line** (`LINE_READ`): a baseline read. Reads that cross a boundary are compared as before
  (ADR-0433).
- **An answer** (`ANSWER_TAKEN`): an intrinsic or dry question. The answer a node keeps does not tell, as
  one over a child that refuses a dry layout is used and not kept.
- **A size asked for twice** (`SIZED_AGAIN`): a parent that lays a child out more than once in one
  layout rests on each size, and the child holds the last. A box below that child may keep its size in
  the last room and change it in the first, so the climb begins at the parent of the highest child
  sized again and not at the change.

`ANSWER_TAKEN` and `SIZED_AGAIN` also send a mark past the relayout boundary that carries them: a fixed room
fixes one size, and the parent rests on more.

Parent data and the list of children are the parent's own input: a change of either marks the parent.

### §3 When the boundary is laid out whole

- More than 16 render objects asked, or something else than a mark queued a boundary.
- A render object between the one that asked and the boundary has no healthy layout: it never had
  one, its last one failed or served a stand-in, or it holds a `LayoutBuilder` that is not built.
- The climb comes to a sliver, or to a child its parent left out.
- 32 layouts did not find where the change ends.

### §4 The paint after it

A render object laid out alone is marked for paint alone, so ADR-0642 paints the part that holds it.
A text that changed often inks another box than it did inside the same size, and the part then
reaches elsewhere. The part around it is painted next, which takes the first over, and so on up to eight
times: a row whose other children or whose background reach as far stands for the walk of the
boundary. A wider part that would hold another changed one is not tried, and the boundary is walked.

### Consequences

- Good, because a number that changes in one row of a column costs 33 µs at 200 rows and 32 at
  3000, in place of 130 and 1565 µs: one render object is laid out and one painted. No part of it grows with
  the rows.
- Good, because a render object and its author are asked nothing.
- Good, because nothing is kept per node but three bits, written by the read itself.
- Bad, because the bits of a line and of an answer stay for the life of the box: below a box asked once,
  from outside too, each change goes on to the one that asked.
- Neutral, because a change whose size does move costs the layouts below the boundary it would have
  cost, and at most 32 that find so.
- Good, because a render object whose layout panics or breaks its contract runs once in the frame: tried
  alone, it is poisoned at once, and its parent takes the size it last had in the same frame.
- Bad, because one whose failure may pass is laid out alone and then in its boundary's layout, so one
  frame tries it twice and logs each. The retry budget counts one.
- Bad, because a read a parent makes of a child that is neither its size nor one of §2 would be missed.
  The random test holds these. One is known: a box that is a relayout boundary in the last of two rooms
  its ancestor was sized in ends a mark there, as before this decision (`docs/gaps.md`).

### Confirmation

- `crates/flui-rendering/tests/layout_from_origins.rs`: random trees in which a parent rests on a size,
  a line, an intrinsic answer or the first of two sizes, under random edits; the places and the picture
  are those of a fresh owner.

## Pros and cons of the options

### 1. Up from the change

- Good, because a layout costs the render objects whose size moved and one more.
- Bad, because a change that does reach the boundary may lay out a flexible child twice: under the
  constraints it had and under those its parent gives it now.

### 2. A later batch for each level

- Good, because it needs no list.
- Bad, because every level costs a batch, and the marks above would no longer say that a layout is
  owed, which the walk, the paint and the semantics read.

### 3. A promise

- Good, because it is free at run time.
- Bad, because a wrong promise is a wrong picture, and the promise is asked of the author.

### 4. Several sizes a node

- Good, because a parent that asks twice is served.
- Bad, because the walk still asks every child, which is the cost here.

## More information

Rune ends a relayout at a node by what its style says can depend on the content, which works for the
closed set of its layout rules. Exact lays out fragments from constraints to a size, and reuses a
fragment of equal height; the boundary is the formatting context there, as it is the relayout boundary
here. Revisit the limit of 16 if profiles show batches of some tens of small changes.
