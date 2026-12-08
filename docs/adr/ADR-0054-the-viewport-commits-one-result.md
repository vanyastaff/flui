# ADR-0054: The viewport commits one result

- **Status:** Accepted (2026-09-04)
- **Date:** 2026-09-04
- **Amended:** 2026-10-11 — implemented geometric clip coverage closes the former rectangular-AA limitation; viewport commitment/degradation rules are unchanged.
- **Amended:** 2026-11-03 — decision 2 reaches below the viewport: a lazy sliver records only a
  measured child extent, never a stand-in (see "Implementation notes").
- **Revised:** 2026-12-08: decision 2 applies and keeps the scroll offset corrections of a
  degraded pass, which "Recorded divergences and gaps" listed as dropped
  ([ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md) §2).
- **Related:** [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) (+ amendment), [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md); issue #537; #833 (the per-pixel rebuild) and #834 (the pipeline's positioned-this-pass stamp)

## Context

A viewport's layout is a loop: attempt a pass, apply a sliver's scroll correction, attempt again,
and accept once the scroll position takes the resulting dimensions. Three things about how FLUI
committed that loop's result were inconsistent with each other and with Flutter
(`rendering/viewport.dart`):

- **Positions were committed by the pass, not by the loop.** Each attempt positioned children as it
  walked, against a size the shrink-wrapping viewport did not yet know (an unbounded main axis
  gives it a provisional size); a second full layout of every child re-ran after acceptance only to
  recompute the physical offsets of a reverse axis, and any correction that pass asked for was
  warned about and ignored. Flutter stores logical offsets in parent data and resolves physical
  offsets at paint (`paintOffsetOf`).
- **A failed child pass is invisible to the viewport.** The pipeline catches a sliver child's panic,
  non-finite geometry or layout cycle in the child's own frame and hands the parent
  `SliverGeometry::ZERO`; the parent accepts a stand-in pass, `apply_content_dimensions` clamps the
  scroll position, and the user's offset teleports. A panic poisons the child on its first failure
  and clears the parent's own `NEEDS_LAYOUT` in the same walk, so there is no retry to wait for.
- **`anchor` and `clip_behavior` did not exist**, and `center_sliver_index` was the mirror of
  Flutter's `center` (forward prefix, reverse suffix walked forward), which made the reference's
  `center` + `anchor` oracles unportable.

## Decisions

1. **Positions are resolved once, at commit.** `layout_child_sequence` stages
   `(slot, layout offset, growth direction, paint extent)`; after the loop accepts, `commit_positions`
   resolves physical offsets against the final size. The shrink-wrapping viewport's second layout
   pass is deleted. Every child is laid out exactly once per accepted pass, and a reverse axis positions from
   the final extent.
   Improvement over Flutter's model: the offsets are committed with the layout, so paint and
   hit-test read state instead of resolving it.
2. **A degraded pass publishes no dimensions.** The layout context reports whether a descendant's
   layout was degraded during this node's pass (a failure turned into a stand-in, or a poisoned
   node served its stand-in) — at any depth, because the walk is depth-first and synchronous. A
   viewport whose pass was degraded still lays out and positions (the tree stays internally
   consistent: every offset and every child geometry come from one pass) but does not apply
   viewport or content dimensions to the scroll position, so the user's offset survives a broken
   child; publishing resumes when the child recovers. A scroll offset correction is not a
   dimension: the pass applies each one a sliver returns and keeps their sum on the offset
   whatever it reads later, because a sliver returns a correction once. A stand-in can carry
   one, the correction its sliver returned before it failed, kept with the sliver's last
   geometry; the viewport drops it where it lays the child out, so each correction it applies
   was measured in that layout, and a sliver between the two forwards it
   ([gaps](../gaps.md#a-failed-sliver-under-another-sliver-replays-the-last-scroll-offset-correction-it-returned)).
   A sliver defers none itself: it cannot tell
   whether the viewport took its correction. Its size is always what the current
   constraints admit, never a stored size a new constraint might reject.
3. **Flutter's center model and `anchor`.** `center` is the first forward child; the reverse group
   is the prefix before it, walked backwards and laid out first, its correction negated; `anchor`
   places the center at `main_axis_extent × anchor`; the content dimensions carry the anchor
   terms; a `center` past the last child is invalid. The name changes (`center_sliver_index` →
   `center`) so every caller of the old semantics is found by the compiler. The sliver hook
   `center_offset_adjustment` — unwired, with zero overrides anywhere in the codebase or in
   Flutter's own sliver family — is deleted rather than wired; see "Implementation notes" for
   the reasoning.
4. **`clip_behavior`** on both viewports (default `HardEdge`, `None` clips nothing); the paint clip
   a child sees is the viewport's bounds shrunk by the previous sliver's overlap (Flutter's
   `describeApproximatePaintClip`); the semantics clip is the bounds extended by the cache extent
   along the axis. The assembler drops a node whose rect falls outside the semantics clip and
   marks hidden a node it forms fully outside the paint clip, in both its full walk and its
   graft; content past the paint clip that merges into an ancestor leaves the ancestor's own
   rect to decide.
5. **Shrink-wrap keeps Flutter's infinite window.** The issue asked that an unbounded main axis
   never reach the grid arithmetic; Flutter passes the infinite window and the lazy objects bound a
   sentinel count (ADR-0053). Laying out with a bounded window and growing would reintroduce the
   non-terminating builder that cap exists for. Recorded as an override of the issue's wording.

## Recorded divergences and gaps

- The wgpu backend originally ignored a clip layer's `Clip` mode. The rect-AA gap that
  remained after #848 is also closed by geometric membership and fractional coverage
  (see "Implementation notes"). Pixel evidence stays per primitive in the engine's
  readback suite.
- `center` is an index, not a key; a key-based center is a follow-up.
- Every setter added here returns no impact on equality. The per-pixel rebuild of the viewport
  subtree on scroll (#833) and the slivers' hit-test child-count snapshot (replaced by #834's
  placed-generation stamp) are closed separately.

## Status of the decisions

All five decisions are implemented (`commit_positions`, the degradation count with
`RenderFlags::GEOMETRY_DEGRADED`, `center`/`anchor`, `clip_behavior` and the two clip hooks on both
viewports); decision 5 needed no code. The follow-ups this record named are closed: #833, #834,
and #850 (layout now marks semantics dirty, see below). The former rect-AA clip gap
is closed by the implemented geometric expression/coverage paths described below.

## Implementation notes

**Decisions 1 and 2.** The walk counts every degradation event (a layout that failed and handed
its caller a stand-in, or a poisoned node that served one), a layout context reports whether that
count moved during its node's pass, and both viewports publish no scroll dimensions from such a
pass, at any depth below the viewport.

**A stand-in is not a measurement.** Withholding dimensions at the viewport is not enough when a
lazy sliver keeps its own record of child extents: the virtualizer's measured extents feed the
anchor correction and the estimate of every item outside the band, so a stand-in written there
moves the first visible item on the failing frame and again on recovery. A box child's layout
therefore answers with `BoxChildSize` through `SliverLayoutContext::measure_box_child`:
`Measured` when the child's own layout ran (a failed descendant below it is that child's own
business), `StandIn` when the walk substituted the value (a failed layout, a poisoned node served
its stand-in, no child in the slot). `RenderSliverList` records only `Measured`, so an item keeps
its previous extent or its estimate while it is broken. Pinned by
`harness_sliver_list_failed_child_keeps_its_extent_through_recovery`,
`harness_sliver_list_poisoned_child_that_never_laid_out_keeps_its_estimate` and
`harness_sliver_list_measures_a_resident_laid_out_over_a_failed_descendant` (the last one guards
against classifying by the degradation count, which would also reject a healthy resident).

**Decision 3.**

- `RenderViewport`'s `center_sliver_index: Option<usize>` (forward prefix, reverse suffix) is
  renamed `center: Option<usize>` and re-meant to Flutter's model: the first FORWARD child: the
  prefix `[0, center)` is the reverse group, walked backwards (`center - 1` down to `0`) and laid
  out FIRST, its correction returned negated; the suffix `[center, child_count)` is the forward
  group, laid out second, always. `None` still means "every child forward" (`center == 0`).
  `Some(n) == child_count` — FLUI's old "no center" spelling — is no longer meaningful under this
  model (Flutter's center is always a direct child): `debug_assert!`ed and, in release, clamped
  to the last child with a one-time warning.
  `anchor: f32` (default `0.0`) is new alongside it. An out-of-range or non-finite `anchor` is
  **clamped rather than asserted** (non-finite to `0.0`), with a one-time warning: it is caller
  input, not an internal invariant, and this library does not panic on a configuration gap — the
  same rule `RenderTable` follows for a baseline alignment with no text baseline. Flutter asserts;
  `NaN` would otherwise poison every offset the layout derives from it. The anchor drives
  `_attemptLayout`'s formulas verbatim
  (`centerOffset`, the reverse/forward remaining-paint/cache-extent splits, the reverse group's
  hardcoded `overlap: 0.0`, the forward group's `overlap` folding in the leading-edge overscroll
  only when there is no reverse group ahead of it) and the anchor terms in
  `applyContentDimensions`'s accepted range. `RenderShrinkWrappingViewport` gets neither — Flutter
  gives it no `center`/`anchor` either, and it keeps its all-forward, no-center layout unchanged.
- The obstruction bookkeeping (`sliver_obstruction_extents`, `max_scroll_obstruction_extent_before`)
  is re-keyed from layout-visit order (a push per child, in the order `layout_child_sequence`
  happened to walk them) to absolute child-slot order (an index-sized `Vec` written by index),
  and the query is direction-aware: a forward child sums `[center, child_index)`, a reverse child
  sums `(child_index, center)` — the slivers closer to `center` than it. Where visit order and
  index order disagree, the old push-order reading reported the wrong slivers.
- `RenderSliver::center_offset_adjustment` — the sliver hook `viewport.dart`'s loop reads once per
  frame (`offset.pixels + centerOffsetAdjustment`) — is DELETED rather than wired. It had exactly
  one implementation in the whole codebase (the trait's own `0.0` default) and zero overrides
  anywhere in FLUI's port of Flutter's own sliver family either (Flutter's base `RenderSliver`
  also just returns `0.0`; nothing in `rendering/*.dart` overrides it) — wiring it would mean a
  new cross-protocol callback (a `SliverCenterOffsetAdjustmentCallback` alongside
  `SliverChildLayoutCallback`, threaded through `DriverBoxLayoutContext`, `ErasedBoxLayoutContext`,
  `LayoutContext`, and `layout_dirty_root`'s closure construction) for a value that can only ever
  evaluate to `0.0` today. Deleting the always-zero hook and using `self.offset.pixels()` directly
  is behaviorally identical to wiring it, so nothing observable changes; if a future sliver family
  genuinely grows in both directions from one scroll offset, the hook is cheap to re-add with a
  real caller at that point.

**Decision 4** has two parts. The first is `clip_behavior` itself: both viewports carry it
(default `HardEdge`), and each clips only when its content overflows **and** the behaviour is not
`Clip::None`, which produces no clip layer at all. `Viewport`, `ShrinkWrappingViewport` and
`CustomScrollView` all expose the knob.

The former gap was the wgpu backend discarding `Clip` mode, leaving the clipped
modes pixel-identical. Current immutable geometric expressions distinguish hard
and antialiased rectangular and rounded clips, and effect-prefix ownership applies
inherited coverage once at the group composite (ADR-0102/0103). Hardware scissors
are conservative culling bounds, not a replacement for the admitted AA geometry.
The public clip readback family requires actual path/rect membership and fractional
coverage; its retained historical test names no longer authorize wrong-pixel equality.

`Clip::AntiAliasWithSaveLayer` opens an offscreen bounded by the clip's own scissor,
including for path clips and inside image filters. Path clips preserve geometric
membership, and filter layers retain ordered draw items from nested groups and the
final segment. Coverage applies once at the finished group composite; the scissor
bounds its work rather than replacing its clip expression. These contracts are
recorded in `crates/flui-engine/ARCHITECTURE.md`.

The second part is the clips a child sees. Two hooks join the render-object trait family beside `excludes_semantics_subtree`:
`describe_approximate_paint_clip(child_slot)` and `describe_semantics_clip(child_slot)`, both
defaulting to `None` and both answering in the node's own coordinates. The semantics walk folds
them down the tree in root coordinates and applies Flutter's `_SemanticsGeometry` rules: a node's
rect is narrowed to what the semantics clip leaves of it, a node the semantics clip leaves nothing
of contributes no node (its children are still walked, since an overflowing child can extend back
into the clip its parent fell outside of), and a node that forms outside the paint clip keeps its
semantics rect and gains the hidden flag — off-screen but reachable, which is what a "scroll to"
action needs. The flag belongs to that node: content merged into an ancestor does not carry it
there, so a node in view stays visible whatever it merges. Paint clips intersect down the chain; a
semantics clip REPLACES the inherited one, so a scrollable inside a scrollable re-grants its own
cache area to its own children.

Both viewports implement both hooks. The semantics clip is the bounds grown by the resolved cache
extent along the scroll axis; the paint clip is the bounds, with the leading edge pushed in by the
overlap a pinned header imposes on that particular child — the correction is computed inside the
layout walk, where the child's own constraints are in hand, and STAGED with the child's position so
only an accepted pass commits it. Size and cache extent are recorded on every pass rather than only
an accepted one, because both come from this viewport's own constraints, which no descendant
stand-in can move.

Three departures from Flutter, all deliberate:

- **No `ensureSemantics` escape hatch.** Flutter lets a sliver force itself into the tree despite
  the clip; FLUI has no `SliverEnsureSemantics` to set it, so shipping the flag would be a seam
  with no consumer. It plugs into `describe_semantics_clip`'s early return when that widget is
  ported.
- **The hooks take a child SLOT and the node's own SIZE, not a child object.** Flutter passes the
  `RenderObject` and the viewport reads `child.constraints`; FLUI's committed result already holds
  the per-slot value, so the slot is enough and no downcast is needed. The size parameter arrived
  with the second implementor (`RenderClip`, issue #847): a clip is always a function of the box it
  clips, and without it every implementor has to commit its own copy of a value the semantics walk
  already holds — and keep that copy honest across every layout path. The viewport's own
  `committed_clips.size` was deleted when the parameter landed; only the resolved cache extent,
  which the walk cannot derive, is still committed.
- **`RenderClip` implements the paint clip since issue #847.** It reports its resolved shape's
  approximate bounds, and `None` for `Clip::None` — the same rule the paint side follows. There is
  no `describe_semantics_clip` counterpart: a clip keeps no cache area the way a viewport does, so
  it has nothing wider than its paint clip to grant. Content a clip cuts away is gone, not merely
  off-screen.

The clips are applied when semantics is ASSEMBLED, so they are only as fresh as the last
re-assembly. Flutter calls `markNeedsSemanticsUpdate()` after every `performLayout()`; FLUI marks
the dirty root of each layout walk for semantics (issue #850), so a scroll — a layout-only frame —
re-publishes the clipped geometry.

The degradation query is deliberately a count-since-context-creation rather than a failure flag:
the pipeline catches a failure in the failing node's own walk frame and hands the parent a
stand-in, so a flag on the direct child sees nothing when the failure is deeper, and a poisoned
node's stand-in is served on later frames with no failure recorded at all.

Two consequences of the same shape:

- **A cache hit inherits the degradation.** Geometry committed by a degraded pass is marked on the
  node (`RenderFlags::GEOMETRY_DEGRADED`, sticky until the node completes a pass in which nothing
  below it degraded). The layout walk's clean-node shortcut counts a degradation when it serves
  such geometry, and a viewport re-lays out rather than serving its own cache for such a child —
  otherwise the broken descendant is never walked and the pass looks healthy, which is exactly
  what happens to a sliver that has scrolled beyond the window.
- **The viewport dimension is published before the pass runs**, as in Flutter, and a page position
  moves `pixels` to keep its fractional page across a resize. The dimension itself is not degraded
  data — it comes from the viewport's constraints — so it is kept, but the offset it moved is
  restored when the pass turns out degraded.
