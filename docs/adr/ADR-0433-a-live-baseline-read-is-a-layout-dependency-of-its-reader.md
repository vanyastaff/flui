# ADR-0433: A live baseline read is a layout dependency of its reader

- **Status:** Accepted (2026-12-09)
- **Date:** 2026-12-09
- **Supersedes:** [ADR-0234](ADR-0234-layout-baseline-composition.md) in full: its composition
  rule is restated in §1 and §3, and §2 adds the dependency it left out
- **Superseded-by:** [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  for §3 only, where a container keeps its line
- **Related:** [ADR-0098](ADR-0098-owned-f64-geometry-values.md) (owned `f64` geometry)
- **Revised:** 2026-12-29: a line read over a `LayoutBuilder` that has not run is an answer of its own
  (§2); 2026-12-30: the walk also enters the children of a box whose line is the highest or the first of theirs (§1),
  so a stack, a wrap, an overflow bar, a row and a column read no line of their own in their layout (§3);
  2027-01-01: Pros and cons and Confirmation name `crates/flui-rendering/tests/text_context.rs` directly; 2027-01-01: the tests are named by the module that holds them.
- **Sources:** `flutter/flutter@3.50.1`, `androidx/androidx@bd68362782016681b60bc8f0a8824e02e823aae1`,
  cited inline

## Context and problem statement

A parent that aligns children on a baseline (a row, a table cell, `RenderBaseline`) reads the
child's line in its own layout through `BoxLayoutContext::child_distance_to_actual_baseline`.
The pipeline answers from the tree as it was last laid out:
`distance_to_actual_baseline` (`crates/flui-rendering/src/pipeline/owner/subtree_arena.rs`)
asks the child's `actual_baseline_raw` and walks through every box that forwards its only child's
baseline, adding each child's committed vertical offset.

The read recorded nothing. A layout mark walks up from the marked node and stops at the first
relayout boundary (`Scheduler`'s mark walk, `crates/flui-rendering/src/pipeline/scheduler.rs`),
walking on past one only when the boundary's layout cache held a memoized intrinsic, dry layout
or dry baseline. A child laid out under tight constraints is a boundary. When such a child moves
its baseline at the same size, its relayout ends at itself, and the parent keeps the child where
the old line put it until something else lays the parent out. `RenderOverflowBar` does this when
its overflow direction reverses which child is on top, and `RenderFirstThatFits` when it shows
another alternative of the same size.

What must a live baseline read leave behind so that a move of that baseline reaches the parent
that read it, and what is the rest of the baseline contract it sits in?

## Decision drivers

- A parent's layout reads the child's size and its baseline; both are its inputs, and a change of
  either must reach it in the same frame, whatever boundary lies between them.
- A relayout boundary keeps its benefit for the marks no reader depends on, and for the marks
  under a reader whose line held. A theater reads every
  child's baseline in each of its layouts to record its own line, so a rule that lays the
  reader out whenever a read child is marked spends its children's boundaries.
- A render node is at its slot budget (`render_node_slot_stays_within_its_budget` bounds
  `RenderNode` at 192 bytes, 200 with the creation site), so a per-node field raises an
  expectation every control pays.
- The answer is the same for every reader of the read: a direct child, a chain of forwarding
  boxes, and the multi-child objects that select a line in their layout.
- `compute_distance_to_actual_baseline` reads the render object as it is now: a property that
  moves the line is visible to a read before the box relays out, so the line a reader saw cannot
  be read again from the box once the box is marked.

## Considered options

1. **Lay the reader out whenever a read child is marked.** The read sets a flag on each box it
   enters, and the mark walk passes a relayout boundary that carries the flag, as it does for a
   boundary whose memoized intrinsics it clears.
2. **Record what the reader saw, and compare it after a relayout below the reader.** The read
   records, per box asked, the line it answered, when its chain holds a relayout boundary. After a
   relayout root's walk the pipeline reads again the line of each recorded box on the root's
   forwarding chain, and marks the box's parent when the line moved.
3. **Read the line before and after the relayout root's walk, keeping nothing.**
4. **Make every box that has a baseline a non-boundary.**
5. **Keep the read unrecorded** and have each object whose line can move at the same size mark its
   parent itself.

### Pros and cons

1. Good: one bit in the flags word a node already has, and the mark walk keeps one rule ("a
   non-empty clear walks on"). Good: this is Flutter's model: `RenderBox.getDistanceToActualBaseline`
   memoizes the line in the child's `_LayoutCacheStorage`, and `RenderBox.markNeedsLayout` marks
   the parent when `_layoutCacheStorage.clear()` returns true "regardless of relayout boundaries"
   (`flutter/flutter@3.50.1 packages/flutter/lib/src/rendering/box.dart:2845`). Bad, measured: the
   eager reads of Stack, Wrap, Theater and the others make every boundary below them relay its
   parent out. Three tests that pin boundary work failed on it: `tests/harness/first_that_fits.rs` (one
   more layout per switch), the layout-poison case
   `a_walk_that_recovers_nothing_marks_nothing_above_its_root` (two nodes laid out where one was)
   and `crates/flui-rendering/tests/text_context.rs` (`shared_text_alias_refuses_raw_queries_and_recovers`). Flutter pays
   less for the same rule because its Stack computes its line on demand and reads nothing in
   layout.
2. Good: the reader relays out only when the line it saw moved, so a boundary under a reader
   whose line held keeps its benefit. This is Compose's model: `NodeCoordinator` compares a
   measure result's alignment lines with the previous ones and calls
   `AlignmentLines.onAlignmentsChanged`, which re-measures the parent when
   `usedDuringParentMeasurement` is set
   (`androidx/androidx@bd683627 compose/ui/ui/src/commonMain/kotlin/androidx/compose/ui/node/NodeCoordinator.kt:214`,
   `LayoutNodeAlignmentLines.kt:187`). Good: a read whose chain holds no boundary records nothing,
   because any mark on that chain already walks up to the reader, so the record holds only reads
   across a boundary and costs nothing in `RenderState`. Bad: the comparison calls user code again
   (`actual_baseline_raw`) after each relayout root that has a recorded read on its chain. Bad: a
   record outlives a reader that stopped reading until the line moves once.
3. Good: no record. Bad: wrong. The read before the walk sees the property the update already
   changed, so the comparison finds no move (`a_baseline_moved_below_a_relayout_boundary_moves_its_reader`
   failed on it).
4. Good: no record at all. Bad: a tight child that nobody aligns on stops being a boundary, so
   every mark below a text or a button walks to the root of the row.
5. Good: no pipeline change. Bad: the rule is held by each object, written once per object, and a
   new object whose line moves at the same size repeats the defect; a parent cannot be marked from
   inside the child's layout.

## Decision

Chosen option: 2, because it makes the read a dependency at the seam every reader passes through,
lays the reader out only when its input changed, and keeps the relayout boundaries that the eager
own-line reads of the multi-child objects would otherwise spend. The record is what the reader
saw, written by each read: it is not a second copy of the box's baseline, which stays computed
from the box's committed layout.

### §1 Baselines compose through committed child offsets

A box names whose line is its own, `RenderObject::line_owner`: itself, the first child that has one, or the
highest of its children (`LineOwner`). The pipeline resolves the answer against its tree. Each edge it
follows adds the child's committed vertical layout offset, and a child the box did not place has no line
in it. Where there are several children the walk enters each, up to the one the line is of where it is the first. It is bounded by the
lease's node count, which admits every valid tree and ends a malformed cycle; a node entered up
the stack ends its branch with no baseline. A line that is not finite is no baseline, and a composed one
past what an `f64` holds stands at the largest distance there is. Paint-only transforms do not move a
layout line.

Single-child sizing and positioning objects opt into this walk instead of keeping a copy of the
child's baseline. Their dry baseline methods derive the child's constraints and offset from the
queried constraints. An origin-preserving wrapper forwards both methods through the shared
baseline macro, independently of its childless sizing policy.

### §2 A read across a relayout boundary is compared after the boundary relays out

`distance_to_actual_baseline` (`crates/flui-rendering/src/pipeline/owner/subtree_arena.rs`)
answers a `ChainLine`: the line, whether a box it entered is a relayout boundary, and whether such a
boundary holds a `LayoutBuilder` whose builder has not run. The layout
callback records a read that crossed one as a `BaselineRead` (the box asked, the kind, the
`ReadLine` it answered: the line's bits, no line, a refusal, or a line not built yet), and the owner
keeps them in
`BaselineReads` (`crates/flui-rendering/src/pipeline/owner/baseline_reads.rs`), one entry per box
asked, keyed by `RenderId`, replaced by the next read of the same box and kind across a boundary.
A record can outlive what its reader last saw (a reader that stopped reading, or whose read no
longer crosses a boundary); a box on its chain is a relayout root again only after a layout of
the reader that reads across a boundary and writes it, so such a record costs at most one
layout of the reader.

After each relayout root's walk that did not unwind, the pipeline climbs from the root through the
boxes whose line may be that of the child it came from, one or several, and notes each one with
a record. When the roots of the batch are laid out, `PipelineOwner::mark_readers_of_moved_lines` reads
the line of each noted box again as the reader would, once however many roots lie below it: a stack may
have a thousand children that are roots, and its line is read from all of them. When any kind the reader saw
answers otherwise it takes the record and marks the box's parent, through the invalidation walk a
degraded parent's mark uses. The mark is served by the same flush, whose next batch lays the
reader out, and its read records again. The comparison runs after the walk's work is committed
(ADR-0287), since it calls user code. A read that panics is a refusal, which no line equals, and
its panic is discarded: the reader's layout asks again, and a panic there is the reader's own
contained layout failure.

A line read over a builder that has not run is not one to align on. The boundary carries
`RenderFlags::HOLDS_UNBUILT` until a layout of it finds every builder below it run, the read makes
the reader's pass provisional, so a viewport above it publishes no range from it, and the build
marks the reader whether or not the line moved. A container that reads its children's lines to
report its own (a column, a wrap) is such a reader too, whatever its alignment: it is laid out once
more when a builder below it runs for the first time.

Removing a subtree evicts its records with its poison records. A detached one keeps them: its
boxes keep the geometry those reads gave them, and a box that takes the constraints it had is
served, so a reader below it does not read again where the subtree is attached. The record of a
root costs the parent it comes to one layout at most.

### §3 Multi-child objects select the line their layout exposes

Stack, Wrap and OverflowBar report the highest natural line of the children they show, a row the highest,
and a column that of the first child that has one
(`Line::Highest` and `Line::Child`, ADR-0521 §6): the walk of §1 reads it where it is asked for, and a dry query runs the
body of the layout. Theater reports the highest onstage child baseline and clears it when no onstage child
reports one. Offstage forwards only while visible. LayoutBuilder forwards its committed child's
live baseline and does no speculative dry work. Flow and custom multi-child delegates have no
baseline by default. Theater and the other boxes that measure several children record their
selected lines in their layout, because
their live query has no child context, and read their children through the layout context, so
§2 covers those reads. A box written as its configuration records none: a reader above it reads its
children, and the reads of §2 are that reader's.

An authored `RenderBaseline` defines its configured same-kind line whenever it has a child,
including a plain box with no natural text baseline. Other kinds derive from the child's actual
line and placement; a childless box has none. Dry queries follow the same policy, which keeps the
table's explicit-baseline contract. Flutter's `RenderBaseline` aligns only a natural baseline;
that policy is not adopted.

### Consequences

- Good, because a line that moves below a boundary at the same size reaches its reader in the
  frame that moved it, through a chain of forwarding boxes included, and a relayout that keeps
  the line costs the reader nothing, unless a builder below it had not run.
- Good, because the record lives in the owner and holds only reads across a boundary: a node
  carries no field for it.
- Bad, because a batch with a relayout root below a recorded box asks that box's line once more per kind
  read, and for a line that is that of one of several children that is a walk over them.
- Bad, because no container written as its configuration keeps its line: rows aligned by their lines and
  nested in each other walk to it again at each level.
- Neutral, because a sliver node has no baseline and is never recorded.

### Confirmation

- `baseline_reads::a_baseline_moved_below_a_relayout_boundary_moves_its_reader`
  (`crates/flui-rendering/tests/baseline_reads.rs`) moves a tight leaf's baseline at the same
  size, directly under the reader and under a forwarding `RenderConstrainedBox`, and holds that
  the reader places the new line, that a move lays out the leaf and the reader and nothing
  else, twice, and that a relayout of the leaf that keeps the line lays out the leaf alone.
- `baseline_reads::a_moved_subtree_keeps_its_marks_and_the_baselines_read_inside_it` moves a subtree
  to another parent, whole and split off a batch, and holds that a line moved before, during or
  after the move reaches its reader.
- `tests/harness/first_that_fits.rs`, `a_walk_that_recovers_nothing_marks_nothing_above_its_root` and
  `crates/flui-rendering/tests/text_context.rs` hold the boundary work option 1
  would have spent.
- The objects harness holds §1 and §3 through
  `harness_stack_baselines_include_positioned_and_aligned_children`,
  `harness_single_child_layouts_preserve_live_and_dry_baselines`,
  `harness_deep_proxy_nesting_preserves_live_baselines`,
  `harness_wrap_reports_its_highest_positioned_baseline`,
  `harness_theater_baselines_follow_only_onstage_children`,
  `harness_offstage_and_layout_builder_forward_live_baselines` and
  `harness_positioned_baselines_answer_no_infinite_sum` (a wrap and the stacks, of a finite distance
  and offset).
  `harness_table_baseline_alignment_lines_up_cells_on_their_shared_baseline` holds the authored
  line, and `harness_baseline_dry_baseline_recomputes_per_kind_offsets_after_relayout` its
  cross-kind and relayout cases.
