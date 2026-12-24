# ADR-0062: The paint queue is the cross-pass record; node flags are intra-pass

- **Status:** Accepted (2026-09-07)
- **Date:** 2026-09-07
- **Revised:** 2026-12-24 (a frame has no compositing phase, [ADR-0528](ADR-0528-a-frame-has-no-compositing-phase.md))

*A frame that fails partway keeps its queue and loses its flags. So anything a
later pass must know lives in the queue entry — including WHY a boundary is
queued.*

## Context

A paint pass that unwinds (a panic outside a render object's own paint, which the walk contains
since ADR-0478) leaves `run_paint` **before** `clear_paint_queue()` and before every commit
(retained captures, layer patches, flag clears). The root descent is all-or-nothing, so the
queue has to survive for the retry.

But the paint walk (`enter_node`) clears node flags **as it walks**: `NEEDS_PAINT` is
cleared before the node paints, which is what makes `mark_needs_paint`'s
idempotence check work and what gives the paint-must-not-redirty assertion its
oracle.

So after a pass that fails partway the two disagree by construction: the queue
names the work, the flags say clean. Any decision that outlives a pass and is
taken from a flag is wrong on the retry.

Issue #536 added a second disposition to the paint phase — a boundary can be
REUSED with one node's effect layers rebuilt, rather than repainted — and that
made the disagreement reachable. Most of the defects that followed had one
shape: a cross-pass decision read from an intra-pass record. Fixing each one
individually only exposed the next ordering.

## Decision

**The paint queue is the authoritative cross-pass record, and it carries its
own reason.** `DirtySets::needs_paint` is a `PaintQueue` of

```rust
PaintEntry { id, depth, kind: PaintKind::Repaint | PaintKind::LayerUpdate(targets) }
```

Node flags remain, and remain cleared mid-walk. They answer "did the current
walk visit this node". They do not answer "what does the next commit owe".

Two rules make ordering a non-issue rather than a family of guards:

- `PaintQueue::enqueue` **upgrades** `LayerUpdate → Repaint` and never
  downgrades. A repaint subsumes an update.
- `enqueue` is reached through one write site, `DirtyTracker::enqueue_paint`,
  which owns mid-phase routing. **Routing comes first, and the cross-queue join
  is deferred to `PaintQueue::append`.** While a pass is running every mark goes
  to the side queue, even for a boundary already in the main one; outside a pass
  the kind is raised wherever the id already lives.

  The tempting rule — "find the id in either queue, then upgrade in place" — is
  the one that loses work, and it is worth stating because it reads as the
  obvious simplification. An upgrade written to the MAIN queue during a pass is
  invisible to that pass (it snapshotted its dispositions before the walk) and
  is then deleted by `clear_paint_queue` before `exit_phase` drains the side
  queue: the boundary grafts this frame and is not queued the next. `append`
  upgrading on collision — where `DirtySet::append` skips duplicates — is what
  makes the deferred join safe.

Consequently update-then-paint, paint-then-update, and a mark arriving after a
failed pass all reduce to the same entry.

## Why the obvious alternatives were rejected

**A side map keyed by boundary** (`layer_update_boundaries`, the first
implementation). Correct only while an invariant — "in the map ⇒ update-only,
queued and not in the map ⇒ repaint" — is preserved at four write sites, and
several defects were a write site that did not. The invariant was also
unfalsifiable at runtime: a `debug_assert` written against the flags could never
fire on the case its own message named, because in that case the flag is false.

**Deferring all flag mutation to commit.** Rejected for three reasons.
`mark_needs_paint`'s `if node.needs_paint() { return; }` is what bounds
invalidation to O(path); with the flag still set mid-walk a mid-paint re-mark
becomes a *silent* no-op instead of being routed to `mid_layout_marks` and
retried. The paint-must-not-redirty assertion loses its oracle entirely. And
`set_was_repaint_boundary` is written for the marks *after* this paint, so it
must survive the current one regardless.

**Putting `kind` on `DirtyNode`.** That type serves the layout and
semantics queues too, where `PaintKind` is meaningless. It would trade one
illegal state for two, and it is two words, which a `SmallVec` payload
breaks. **Unasserted:** no test pins this.

## Divergence from Flutter, and why it does not port

Flutter's `PipelineOwner.flushPaint`
(`.flutter/packages/flutter/lib/src/rendering/object.dart`, tag `3.44.0`)
**consumes** the queue before walking:

```dart
final List<RenderObject> dirtyNodes = _nodesNeedingPaint;
_nodesNeedingPaint = <RenderObject>[];
```

It then classifies each entry by reading `node._needsPaint` /
`node._needsCompositedLayerUpdate`, and clears both during the walk. Flags are
authoritative there, and soundly so: there is no surviving second record for
them to disagree with, and Flutter iterates boundaries independently
(`repaintCompositedChild` per entry), so one throwing node does not abandon the
rest.

FLUI inverts the authority because it made the opposite choice about failure:
the queue survives so the frame can be retried whole. That predates #536 — #536
is simply the first feature to collide with it.

## Consequences

- A new paint disposition is a `PaintKind` variant, and its precedence is a
  join in `enqueue` rather than a guard at each mark site.
- The classification cannot be observed to disagree with the queue, because
  there is no second record. What remains checkable — and is checked with a
  `debug_assert` at the dereference — is that the position index tracks the
  entries.
- `PaintQueue::append` upgrades on collision, unlike `DirtySet::append`, which
  skips duplicates. Skipping would lose a repaint queued mid-paint.
- The residue scan is driven by a walk-recorded `visited` set rather than by
  `needs_paint()`, for the same reason this ADR exists: keyed on the flag it
  went silent over exactly the entries it is meant to catch, and it is the only
  diagnostic on that path.
- Not addressed here: `is_repaint_boundary()` has two currencies of its own —
  the live trait answer that paint reads and the insert-time storage flag the
  scheduler reads. They cannot disagree today because no
  production render object varies its boundary status. Tracked in issue #995.
