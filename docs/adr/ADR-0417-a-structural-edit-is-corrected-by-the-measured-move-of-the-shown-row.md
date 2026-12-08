# ADR-0417: A structural edit of a lazy sliver is corrected by the move of the shown row, measured on the rows as laid out

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0051](ADR-0051-anchor-stationary-scroll-correction.md) (decision 1: the structural-edit clause, and the accumulator for a sliver whose rows its offset index does not place)
- **Related:** [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md) (the offset index
  and `Virtualizer::splice`), [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) (the
  in-frame fixpoint that re-runs the layout a correction asks for),
  [ADR-0054](ADR-0054-the-viewport-commits-one-result.md) (a pass the viewport stops commits
  nothing), [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (a pinned row moves no offset)
- **Sources:** `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7`, `androidx/androidx`
  at the `androidx-main` head read on 2026-12-08 (no commit pin was reachable), both cited inline

## Context and problem statement

ADR-0051 decision 1 keeps the first visible item of a lazy sliver pixel-stationary. For a
structural edit between two passes it names the number: `Virtualizer::splice` moves the anchor
index with its item and returns a correction, and the sliver returns the sum of those
corrections as the scroll offset correction of a pass that does nothing else, before its walk
queries.

`RenderTreeSliver` (`crates/flui-objects/src/sliver/sliver_tree/`) is the first and only caller
of `splice`, and its rows do not lie at the offset index's offsets. A reveal block
(`RevealMap`, `reveal.rs`) hides `(1 - t)` of its rows' extent while it animates, and a row
starts where the index puts it less what the blocks at or above it hide. A splice's correction
is a difference of index offsets, so whenever a block above the shown row is part-way hidden the
sum is wrong by what that block hides:

| Event above the shown row | Splice sum (index) | Move on screen |
|---------------------------|--------------------|----------------|
| An expand inserts two 50 px rows as a block revealed at `t = 0` | +100 | 0 |
| That block's reveal reaches `t = 0.5` | nothing (no splice) | +50 |
| A collapse that ended removes a block its reveal already hid whole | −extent of the block | 0 |

Over a whole reveal the two agree: the expand's +100 is shown by the reveal's progress, and the
collapse's removal follows a reveal that already took its extent off the screen. Step by step
they do not, and the second row shows that a splice sum cannot express a reveal's progress at
all. The question: what correction does a lazy sliver return for a structural edit, and where
does that rule apply?

## Decision drivers

- The row at the top of the viewport does not move on screen when rows above it are added,
  removed, revealed, hidden or answered again (ADR-0051's goal, which stands).
- One owner for the correction a sliver owes: an edit, a reveal's tick and a walk's answers each
  move the shown row, and three records summed by three rules disagree for some order of events
  (`AGENTS.md`, "Recurring defects").
- A correction is relative to the scroll offset its point was observed at, and a pass the
  viewport stops (ADR-0054) applies nothing: the correction stays owed until a layout shows it
  applied.
- `flui-rendering` is frozen while ADR-0304, ADR-0305 or ADR-0306 has a bullet in `docs/gaps.md`:
  the scroll protocol (`ScrollPosition.pixels`, `SliverGeometry::scroll_offset_correction`) is
  absolute pixels and stays so.
- The work a correction adds to a layout is no more than the reveal map's own queries cost:
  polylogarithmic in the rows and linear in the reveals, never linear in the rows.

## Considered options

1. The sum of the splices' corrections (ADR-0051 decision 1).
2. The splice sum adjusted by the reveal map: each splice's correction scaled by what the blocks
   over its rows show, plus a term per reveal tick.
3. The move of the shown row, measured on the rows as laid out (`TreeAnchor`).
4. An item-relative scroll position: the first visible row's key and the offset into it, as
   Compose and GPUI hold it.
5. No correction for a structural edit, as Flutter's `TreeSliver` does.

## Decision

Chosen option: 3, because it is the one number that is right at every step of a reveal, it
reads one record the layout already builds (the reveal map over the index), and it covers an
edit, a reveal's progress and an answer asked again with one rule.

### §1 What a structural edit owes

After every layout that walked its band the sliver records the point the viewport showed,
measured on the rows as laid out: the first row whose visible part ends past the scroll offset
and where that row started, or the rows' end when the viewport is scrolled past them, or nothing
at the sliver's start. A structural edit moves the recorded row with its index; a row the edit
removed lands on the row now at the edit. The next layout at the scroll offset the point was
recorded at measures how far the rows as laid out now move that point and returns it as the
scroll offset correction of a pass that does nothing else, before its walk queries; the viewport
lays the sliver out again at the corrected offset. A layout at another offset was moved there by
a scroll and owes nothing. The correction `Virtualizer::splice` returns is not read, and the
walk's own index-space correction is not added to it.

A correction is owed until it is seen applied. A layout at the offset that returned it is one
the viewport ran without applying it (a pass it stopped over a failed descendant, or a layout
that failed during or after its walk): that layout walks the band and returns, on its geometry,
the correction still owed plus whatever an edit, a reveal or an answer moved the point since. A
walk that fails part-way records what its answers moved the point before it returns the failure.
A replaced roster forgets the point and what is owed.

The shape is one private owner per sliver (`crates/flui-objects/src/sliver/sliver_tree/anchor.rs`):

```rust
/// The point of the rows the viewport showed.
pub(super) enum Shown {
    /// The leading edge of `row`, which started at `at`.
    Row { row: usize, at: f64 },
    /// The viewport scrolled past the rows' end, which lay at `total`.
    PastEnd { total: f64 },
}

/// What one layout does before it walks the band.
pub(super) enum Step {
    /// Return this correction alone, positioning nothing.
    Alone(f64),
    /// Walk the band, returning `owed` plus what the walk itself moves `from`.
    Walk { owed: f64, from: Option<Shown> },
}

pub(super) struct TreeAnchor {
    /// The point the last walked layout recorded, and the scroll offset it is valid at.
    point: Option<(f64, Shown)>,
    /// The correction returned at that offset, not yet seen applied.
    owing: Option<(f64, f64)>,
}

impl TreeAnchor {
    pub(super) fn edit(&mut self, edit: RosterEdit);
    pub(super) fn forget(&mut self);
    pub(super) fn prepare(&mut self, scroll: f64, map: &RevealMap, virtualizer: &Virtualizer) -> Step;
    pub(super) fn walked(&mut self, scroll: f64, correction: f64, map: &RevealMap, virtualizer: &Virtualizer);
}
```

`RenderTreeSliver::splice` calls `edit` for each spliced edit, `reset` calls `forget`, and
`lay_out` calls `prepare` before the walk and `walked` after it, whether the walk returned or
failed. Nothing else writes the correction the sliver returns. A correction lost to rounding
(`offset + owed == offset`) is not returned, so no layout returns the same correction forever.

### §2 Where the rule applies

The rule applies to every lazy sliver that edits its rows between passes, not only to one whose
rows animate in and out. Where a sliver's rows lie at its index's offsets the measured move and
the splice sum are one number, so the rule costs nothing there; where they do not, the sum is
wrong. One rule that is right in both cases replaces one that is right in only the first.
Today `RenderTreeSliver` is the only sliver that splices. A second one takes the same
measurement, and the owner then moves down to the shared sliver code beside
`virtualized_band.rs`.

A sliver whose rows its offset index does not place (the tree, whose reveals move them) also
takes its pass's own correction this way: it measures what the walk's answers moved the shown
row and discards the walk's accumulated correction, which is in the index's coordinates for the
reason above. This record therefore also supersedes ADR-0051 decision 1's in-pass accumulator
for such a sliver. The accumulator remains the rule of the slivers whose rows lie at their
index's offsets (`RenderSliverList`, `RenderSliverVariedExtentList`), where its sum is the
measured move. ADR-0051's other parts stand: the anchor stays pixel-stationary in either scroll direction
(decision 2) and its oracle case stays replaced (decision 3).

### Consequences

- Good, because a toggle, a reveal's tick or a first answer above the viewport leaves the top
  row where it was at every frame of an animation, not only once it ends.
- Good, because the correction has one writer, so an edit made while an earlier correction is
  still owed adds to it instead of replacing it, and a pass the viewport stopped loses nothing.
- Good, because the measurement reads the `RevealMap` the layout already builds: a
  row's place is `O(log n + k)` and the shown row at an offset `O((log n + k) log n)` for `k`
  reveals (`reveal.rs`), with no record kept per edit or per tick.
- Bad, because `Virtualizer::splice` still takes an anchor and computes a correction that no
  sliver reads, and two records in the frozen `flui-rendering` still state the splice sum as the
  rule (its `ARCHITECTURE.md`, "Lazy-sliver scroll correction", and the doc of
  `Virtualizer::splice`); `docs/gaps.md` holds that debt until the next change to the crate.
- Neutral, because the scroll protocol is unchanged: the viewport applies a correction and lays
  out again in the same pass, as ADR-0051 decided.

### Confirmation

The rows of `crates/flui-objects/tests/harness/tree_sliver.rs` (`family_tree_sliver`) hold it:

- `harness_tree_sliver_a_toggle_above_the_viewport_keeps_the_top_row_in_place`: four rows
  inserted above the top row move the offset by their 200; two rows inserted as a block revealed
  at `t = 0` move nothing, where the splice sum would move it by 100; revealed by half they move
  it by 50, which no splice expresses; a removal that takes the top row lands on the row after
  it; a jump in the frame of an edit owes nothing; at the sliver's start inserted rows show; a
  pass the viewport stops returns the correction again at the next layout at that offset, and an
  edit made before it adds its 100 to the 200 still owed; scrolled past the tree, a removal keeps
  the sliver after it in place.
- `harness_tree_sliver_keeps_the_top_row_in_place_when_rows_above_are_first_asked`: the walk's
  first answers move the top row and the correction puts it back; with a block half revealed
  above it the top row's place is its index offset less the 500 the block hides.
- `harness_tree_sliver_a_walk_that_fails_owes_what_its_answers_moved`: a walk that fails
  part-way owes what its stored answers moved the shown row.

The order of a structural correction before the walk's queries, kept from ADR-0051, stays held
at the index by `a_splice_correction_is_applied_before_the_next_query`
(`crates/flui-rendering/tests/virtualizer.rs`).

## Pros and cons of the options

### 1. The sum of the splices' corrections

- Good, because `Virtualizer::splice` already computes it in `O(log n)` from the extents the edit
  inserted and removed, with no layout needed.
- Good, because it is exact for a sliver whose rows lie at the index's offsets.
- Bad, because it is in the index's coordinates: while a block above the shown row is part-way
  hidden it is wrong by what the block hides, so the top row jumps at the edit and drifts back
  as the reveal runs (the table above).
- Bad, because it covers edits only: a reveal's progress moves the shown row with no splice, so
  the sliver would need a second source of corrections beside it.

### 2. The splice sum adjusted by the reveal map

- Good, because it keeps the splice's `O(log n)` correction and adds a term only while a reveal
  runs.
- Bad, because the correction then has three sources (the splices, each tick, the walk's
  answers), each adjusted by its own rule for what the blocks show at that moment; an edit
  inside a block, nested blocks and a block that starts or ends between two layouts are each an
  order of events where the rules disagree, the defect of state spread over several records.
- Bad, because the adjusted sum is the measured move computed the long way: once correct it
  equals option 3, with more code to keep correct.

### 3. The move of the shown row, measured on the rows as laid out

- Good, because it is exact at every step of every reveal, for an edit, a tick and an answer
  alike, from one record.
- Good, because the owed-until-applied rule falls out of the same record: the point and the
  offset it is valid at say whether the viewport applied the last correction.
- Bad, because it needs the layout's reveal map before the walk, so the correction is taken at
  the next layout, not at the edit; the viewport's correction pass already runs there.
- Bad, because the splice's own correction is left unread: `flui-rendering` keeps an API output
  and two documents of the rule this replaces until its freeze lifts.

### 4. An item-relative scroll position

Compose holds its lazy list's position as the first visible item and the offset into it
(`LazyListScrollPosition.kt:29-32`), restores that item by key after an edit above it
(`updateScrollPositionIfTheFirstItemWasMoved`, `:89-106`), and records it from each measure
result (`updateFromMeasureResult`, `:51-64`). Its item animations run after the measure
(`LazyListMeasure.kt:401`, `layout/LazyLayoutItemAnimator.kt:39-47`) and do not feed the
position. GPUI's `ListOffset { item_ix, offset_in_item }` is the same shape (ADR-0051, "Market
evidence").

- Good, because the shown row is stationary under any change above it by construction, with no
  correction pass.
- Bad, because FLUI's scroll protocol is absolute pixels: `ScrollPosition.pixels`, nested
  scrolling (ADR-0209) and every sliver's geometry read it, and changing it is a change to the
  frozen `flui-rendering` and every viewport and sliver.
- Bad, because Compose's anchor is the item's laid-out place, not an animated one: an
  appearance or placement animation runs as a visual offset after the measure. A tree reveal is
  layout (it changes the extent the sliver reports and where its rows are hit), so FLUI would
  still need the measurement on the rows as laid out that option 3 takes.

### 5. No correction for a structural edit

Flutter's `RenderTreeSliver` extends `RenderSliverVariedExtentList` and adds no correction of its
own (`flutter/flutter@ae9b586f packages/flutter/lib/src/rendering/sliver_tree.dart:192-200`); its
index for a scroll offset subtracts what the animating blocks hide (`:216-247`), and the only
correction its base class returns is for leading children that are no longer present
(`sliver_fixed_extent_list.dart:384-393`).

- Good, because it needs no record at all.
- Bad, because an expand or a collapse above the viewport moves every visible row by the block's
  extent, the content jump ADR-0051 declined for every lazy sliver.

## More information

- ADR-0051 decision 1 is superseded for its structural-edit clause, and for its accumulator
  only where a sliver's rows do not lie at its offset index's offsets; its record keeps its
  text (`docs/adr/README.md`, "Rules").
- The code: `crates/flui-objects/src/sliver/sliver_tree/anchor.rs` (the owner) and `mod.rs`
  (`splice`, `reset`, `lay_out`); the rule as the crate states it is in
  `crates/flui-objects/ARCHITECTURE.md`, "A tree sliver lays out a roster's rows and keeps the
  shown row in place".
- Revisit when the scroll protocol is next opened (the render-scaling freeze lifts): an
  item-relative position (option 4) would remove the correction pass, and the measurement on the
  rows as laid out would become the way that position is restored under a reveal.
