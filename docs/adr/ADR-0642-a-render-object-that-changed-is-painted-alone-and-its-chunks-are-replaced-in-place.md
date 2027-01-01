# ADR-0642: A render object that changed is painted alone and its chunks are replaced in place

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (§2 the stretches a repaint takes over, §4 damage),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) (what a clip
  hides is measured), [ADR-0478](ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md) (a paint that panics),
  [ADR-0640](ADR-0640-a-value-worked-out-from-others-wakes-its-readers-only-when-it-changed.md)
  (the frame this was the largest part of)
- **Sources:** the trees of zgx, Rune, Exact, Taffy and Morphorm, read for the algorithms; the
  numbers are FLUI's own

## Context and problem statement

One box of a list changes its colour. Its boundary is recorded again: the walk enters the list, and
each of its siblings is asked whether it may be taken over, is copied into a new stream, and is
indexed there. No sibling paints, and yet each costs about 0.3 µs, so the frame costs 80 µs at 200
rows and 1131 µs at 3000, 78 % of it in that walk and that copy. How does a change of one render
object cost what it drew and not what stands beside it?

## Decision drivers

- One way to write a render object: no second paint method, no promise an author has to keep.
- The picture is the one a walk of the boundary gives, in every case; where that is not certain, the
  walk is what runs.
- Damage stays the footprint of what changed.
- No per-node cache that a new kind of change could forget to clear.

## Considered options

1. Paint the changed part into a content of its own, compare it with what stood there, and replace
   its chunks over the shared stream.
2. Patch the retained draw list at a node, each kind of node by code that knows its fields.
3. More repaint boundaries, put around what changed by a heuristic.
4. Make the walk and the copy cheaper by a constant.

## Decision

Chosen option: 1.

### §1 Which part is painted

The paint queue names the boundary a mark leads to. It now keeps the marked render objects beside it
(`PaintQueue::marked`). For each, the way up to the boundary finds the highest render object that
changed itself, and from there the innermost one that has a settled `Stretch` of the published
content. That part alone is walked, at the spot it was last painted at, into a content of its own
(`pipeline/owner/paint/in_place.rs`).

A root that is no boundary paints into the frame's content, past the one layer the frame adds of its
own. That content is patched the same way: every window has one.

An update of an effect layer is settled before the paint. A render object that already owes a paint
when it asks for one is therefore marked as changed itself, so the part starts at it and not at the
mark below it.

### §2 When it takes the place of what stood there

`ContentBuilder::redraws_run` compares the fresh entries with the ones of the stretch: the same
render objects' chunks, effects with equal layers, in the same scopes. What the walk reports of the
part, how far it reaches and what it reads, has to equal what the last one reported. Then the
chunks that differ are the whole change, and the marks above the part are cleared.

Where only the reach is another, the part around it is tried (ADR-0643 §4). A boundary is painted by a
walk as before when none holds, and when one of these does:

- the boundary changed itself, or no settled stretch lies between it and what changed;
- its record is stale, or the pass before unwound;
- the part holds a slotted boundary or a follower, or draws an annotated region, whose value is equal
  to none;
- the part lies in a space a track moves, as the rows of a list that coasts do, or is placed by a
  paint anchor outside the content: its spot does not say where it stands now;
- the part has more than 64 entries and than half of the content's;
- there are more parts than 16 and than one in eight of the content's entries, or more marks in the
  frame than four times what that comes to for all its queued boundaries.

The parts painted until then are kept for that walk (`DrawnPart`): where it comes to one at the same spot
it takes it over, so no render object paints twice for a frame. Their marks stand until it does, so a
walk that comes by another way paints them, and a mark that the paint of the part did not come to,
under a layer that shows nothing, stands after it too. A part that slotted a boundary or a follower in its new
paint is not kept, and is painted again.

### §3 A content holds redrawn chunks beside its stream

`SceneWriter::with_chunks` shares the stream, its indexes and the layers, and keeps the redrawn
chunks sorted by entry. A reader sees them through `BoundaryContent::entries`, which is a view
(`ContentEntries`) and no longer a slice. The indexes of the stream hold for a redrawn chunk because
it has the bounds, textures and native views of the one before it; where it has not, or more than 16
and than one in eight entries are redrawn, the stream is built anew. Damage pairs two contents of
one stream by the redrawn entries alone.

### Consequences

- Good, because the frame of one changed box costs 18 µs at 200 rows and at 3000 alike, in place of
  80 and 1131 µs, and paints the changed render object alone.
- Good, because nothing is asked of a render object: a mark and the two contents decide.
- Good, because nothing new is kept per node.
- Neutral, because a part that reaches farther than it did, as a shadow that grows, is painted with
  the ones around it until one reaches as far as before ([ADR-0643](ADR-0643-a-layout-begins-at-the-changed-node-and-ends-where-a-size-stays.md)
  §4), and where none does its boundary is walked.
- Bad, because `BoundaryContent::entries` no longer gives `&[Entry]`, and a read of an entry by
  position searches the redrawn ones.
- Neutral, because a change that lays out is painted so only where its layout ends below the relayout
  boundary ([ADR-0643](ADR-0643-a-layout-begins-at-the-changed-node-and-ends-where-a-size-stays.md)).

### Confirmation

- `crates/flui-rendering/tests/painted_in_place.rs`: what is painted, and each case that falls back.
- `random_edits::a_retained_scene_is_a_fresh_one_after_random_edits`: recoloured strips among the
  edits; every frame equals a fresh owner's, colours included.
- `crates/flui-layer/tests/scene_chunk_update.rs`, and the random scenes of `scene_damage` and
  `scene_bounds`, which publish redrawn chunks against the full diff.

## Pros and cons of the options

### 1. Paint the part, compare, replace

- Good, because the comparison is over what was drawn, so no invalidation rule is added.
- Bad, because a content has a second list its readers go through.

### 2. Patch the draw list by kinds of nodes

- Good, because nothing is walked and nothing compared; zgx does this.
- Bad, because the kinds are a closed set there. A render object of an application draws by code of
  its own, and a second way to say what it draws would have to agree with its paint for ever.

### 3. A boundary around what changed

- Good, because no new path exists.
- Bad, because a boundary costs a scene node, a placement and a culling test in every frame, and a
  list whose every row may change would be one boundary a row.

### 4. A cheaper walk

- Good, because a repaint of any kind gains.
- Bad, because the cost still grows with the siblings: a tenth of it is 100 µs at 3000 rows.
