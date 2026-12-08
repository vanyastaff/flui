# ADR-0417: A structural edit of a lazy sliver is corrected by the move of the shown row, measured on the rows as laid out

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0051](ADR-0051-anchor-stationary-scroll-correction.md) (decision 1: the structural-edit clause, and the accumulator for a sliver whose rows its offset index does not place)
- **Related:** [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md) (the offset index
  and `Virtualizer::splice`), [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) (the
  in-frame fixpoint that re-runs the layout a correction asks for),
  [ADR-0054](ADR-0054-the-viewport-commits-one-result.md) (a degraded pass publishes no
  dimensions and keeps the corrections it applied),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (a pinned row moves no offset)
- **Sources:** `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7`, cited inline

The owner delegated the decisions of UI behaviour and of following a standard to the agent that
writes them. This record was accepted under that delegation, with no separate acceptance by the
owner.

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

Over a whole reveal the two agree. Step by step they do not, and the second row shows that a
splice sum cannot express a reveal's progress at all.

Two more facts bound the answer. `RenderSliverVariedExtentList` already has an owner for the
same question asked of answers instead of edits: `AnswerSettlement`
(`crates/flui-objects/src/sliver/answer_settlement.rs`) records the point the viewport showed
when a change of answers began and returns how far the change moved it. And before this record
a correction a sliver returned reached the scroll position only when the viewport's pass ended
in an accepted proposal: a pass that read a stand-in, or one a later attempt failed, dropped it
(the divergence ADR-0054 recorded), so a sliver that wanted its row kept had to guess whether
its correction was taken.

The question: what correction does a lazy sliver return when its rows change, who owns the
state that correction needs between layouts, and what becomes of a correction once returned?

## Decision drivers

- The row at the top of the viewport does not move on screen when rows above it are added,
  removed, revealed, hidden or answered again (ADR-0051's goal, which stands), in a frame that
  also scrolls as much as in one that does not.
- One owner for the correction a sliver owes. An edit, a reveal's tick and a walk's answers each
  move the shown row, and a list and a tree ask the same question of different rows: records
  summed by several rules, or two owners of one rule, disagree for some order of events
  (`AGENTS.md`, "Recurring defects").
- A sliver cannot tell whether the viewport took its correction (ADR-0054 rejects a
  sliver-local deferral for that reason), so no rule may depend on the sliver knowing.
- A reveal is a layout result, not a paint effect: the extent the sliver reports, the place of
  the slivers after it, the scroll range and where a row is hit all follow the block as it
  opens. A reveal that moved pixels only would leave the scroll extent and every later sliver to
  jump at the toggle.
- User code runs inside the layout (an extent answer, a roster's `edits_since` and `row_of`). A
  refusal or a panic at any of them leaves state the next layout can continue from.
- `flui-rendering` is frozen while ADR-0304, ADR-0305 or ADR-0306 has a bullet in `docs/gaps.md`:
  the scroll protocol (`ScrollPosition.pixels`, `SliverGeometry::scroll_offset_correction`) is
  absolute pixels and stays so. The viewports are in `flui-objects` and are not frozen.
- The work a correction adds to a layout is no more than the reveal map's own queries cost:
  polylogarithmic in the rows and linear in the reveals, never linear in the rows.

## Considered options

1. The sum of the splices' corrections (ADR-0051 decision 1).
2. The splice sum adjusted by the reveal map: each splice's correction scaled by what the blocks
   over its rows show, plus a term per reveal tick.
3. The measured move of the shown row, recorded by an owner private to the tree after each walk
   and owed at the scroll offset it was recorded at until a layout shows it applied.
4. The measured move of the row the layout's own offset names, taken by the settlement the
   varied-extent list already has, returned once and kept by the viewport.
5. A reveal at paint time: rows keep their final extents in the index, and a block slides and is
   clipped by paint, hit testing and semantics only.
6. An item-relative scroll position: the first visible row's key and the offset into it, as
   Compose and GPUI hold it.
7. No correction for a structural edit, as Flutter's `TreeSliver` does.

## Decision

Chosen option: 4, because it is the one number that is right at every step of a reveal, it needs
no ticket that a scroll, a stopped pass or a failed layout can invalidate, and it gives the list
and the tree one owner of one rule.

### §1 What a change of the rows owes

A scroll offset is a place in the rows as the last layout laid them out. A layout therefore
takes its point at its own scroll offset on those rows, before it changes anything: the first
row whose visible part ends past the offset, with where that row started and the offsets at
which it was the first visible; the rows' end when the viewport is scrolled past them; or
nothing at the sliver's start. It then applies what changed since: the roster's edits, the
fractions its reveals show now, the answers it asks.
An edit moves the recorded row with its index. A row the edit removed leaves nothing to stand a
distance into: the viewport's leading edge lands on the leading edge of the row now at the edit,
or on the rows' end when the edit took the tail.

The correction is how far the rows, as laid out now, moved that point. A move known before the
walk is returned alone, as the scroll offset correction of a pass that positions nothing, and
the viewport lays the sliver out again at the corrected offset. Otherwise the layout walks its
band and returns, on the walk's geometry, what the walk's answers moved the point.

The move does not depend on where the viewport stands, so a layout whose offset also moved (a
drag, a fling, a jump, a sliver above that changed its extent) returns it like any other: the
row its new offset names stays where the scroll put it. Rows no layout has shown owe nothing,
so a sliver whose rows are asked before its walk lands exactly at the offset it is mounted at.

The correction `Virtualizer::splice` returns is not read, and a tree does not read the walk's
own accumulator either, both being in the index's coordinates.

### §2 A returned correction is applied and kept

A sliver returns a correction once and drops its point with it. It keeps no record of a
correction "not yet applied".

The viewport makes that sound. `RenderViewport` and `RenderShrinkWrappingViewport` apply every
nonzero correction an attempt hands them, in a pass that read a stand-in too, and keep the sum
whatever becomes of the pass: a degraded pass that publishes no dimensions (ADR-0054 decision
2), an attempt that fails after an earlier one was corrected, and a proposal the offset refuses
all give the scroll offset the corrections gathered so far (`ViewportCore::keep_corrections`,
which notifies no listener).

A stand-in can carry a correction. The layout walk serves a sliver whose layout failed the
geometry it last kept for it, and when the sliver returned a correction and then failed at the
corrected offset, that geometry is the one with the correction. The viewport drops it where it
lays the child out (`without_replayed_correction`: the pass is degraded and the geometry is the
record the child held before the call), so every correction the loop applies is a measurement
of that layout. A sliver between the viewport and the failed one forwards the replayed
correction as its own (`docs/gaps.md`, "A failed sliver under another sliver replays the last
scroll offset correction it returned").

A correction the offset cannot hold (one lost to rounding at an offset of `1e16`) is returned
once like any other; the next layout takes a new point and finds nothing moved.

### §3 A layout that does not return keeps its point

The point is written before the first change and dropped only where the layout returns, so a
refused answer, a failure after the walk (a pinned row that refuses) and a panic that unwinds
through the layout all leave it as it was taken. What the next layout does with it depends on
its own offset:

- **The offset names the kept row** (the same offset, another at which that row was the first
  visible as it lay, which under a reveal is not the row's own extent, or for
  the two edge points an offset still at the start or still past the old end). The layout takes
  no new point. It measures everything that moved the kept one, the failed layout's stored
  answers and edits included, and returns the whole correction.
- **The offset names another row.** The failed layout changed the index and laid nothing out,
  so where that other row lay before the change is recorded nowhere. The layout takes its point
  once it has applied what changed since, and measures its own walk only: it shows what its
  offset holds, and owes nothing of the failed layout's changes.

### §4 A roster the index cannot be edited into says where the shown row went

A revision of another roster, one whose edits outran its bounded log, or one whose edits do not
add up to its length resets the index, and every row is asked again. The recorded row then
moves to the row the new revision names for it:

```rust
pub trait TreeRowDelegate: Any + fmt::Debug {
    /// The row of this revision that holds what row `row` of `earlier` held. `None`, the
    /// default, keeps nothing in place.
    fn row_of(&self, _earlier: &dyn TreeRowDelegate, _row: usize) -> Option<usize> { None }
    // ...
}
```

`None`, or a row past the new rows, drops the point: the new rows are shown from the scroll
offset the old ones were, and nothing of the old rows is owed. The delegate is asked before the
index changes, so a panic in it leaves the index and the point for the next layout.
`TreeSliver`'s roster answers by the node of the row (`Eq + Hash`), from an index it builds the
first time a revision is asked, so a new source handle, a new extent rule and a burst of edits
past the log all keep the row at the top by its node.

### §5 One owner, and where the rule applies

`AnswerSettlement` owns the point for `RenderSliverVariedExtentList` and `RenderTreeSliver`
alike. What differs between them is only where a row lies, which each states through one trait:

```rust
/// Where a sliver's rows lie as it lays them out.
pub(super) trait LaidRows {
    fn len(&self) -> usize;
    fn start(&self, row: usize) -> f64;
    fn total(&self) -> f64;
    /// The first row whose visible part ends past `position`.
    fn row_at(&self, position: f64) -> usize;
    /// The offsets at which `row` is the first row visible, `from..to`.
    fn shown_first(&self, row: usize) -> (f64, f64);
}

impl LaidRows for Virtualizer { /* the index's own offsets */ }
impl LaidRows for RevealedRows<'_> { /* the index's offsets less what the reveals hide */ }

pub(super) enum Settled {
    /// Return this correction alone, positioning nothing.
    Alone(f64),
    /// Walk the band.
    Walk,
}

impl AnswerSettlement {
    /// Takes the point `rows`, as last laid out, show at `offset` (§1), or keeps the one a
    /// layout that did not return left while `offset` names its row (§3).
    pub(super) fn begin(&mut self, rows: &impl LaidRows, offset: f64);
    /// Moves the recorded row with an edit of the rows.
    pub(super) fn edit(&mut self, at: usize, removed: usize, inserted: usize);
    /// Moves the recorded row to `row` of the rows that replaced its own, or drops it (§4).
    pub(super) fn follow(&mut self, row: Option<usize>);
    /// What the layout does before it walks.
    pub(super) fn settle(&mut self, rows: &impl LaidRows, offset: f64) -> Settled;
    /// How far `rows`, as laid out now, moved the point.
    pub(super) fn moved(&self, rows: &impl LaidRows) -> f64;
    /// The layout walked and is returning: the point is dropped.
    pub(super) fn close(&mut self);
}
```

Nothing else in either sliver writes the correction it returns. The rule applies to every lazy
sliver whose rows change between passes by an edit, a reveal or an answer asked again. Where a
sliver's rows lie at its index's offsets the measured move and the walk's accumulator are one
number wherever the walk has a row to measure against. Past the list's end it has none (it
anchors on the last row's start, which an answer for that row does not move), so the
varied-extent list returns the settlement's move for its walk as well as before it, and the
walk's accumulator only in a first layout, which has no point. Where the rows do not lie at the
index's offsets, the tree discards the accumulator and measures.

This record therefore supersedes ADR-0051 decision 1 in two places: its structural-edit clause
(the splice sum), and its in-pass accumulator for a sliver whose rows its offset index does not
place. The accumulator remains the rule of `RenderSliverList`, whose children are measured and
whose failed walk is its own gap (`docs/gaps.md`, "A sliver list returns a failed walk's
correction at any offset"). ADR-0051's other parts stand: the anchor stays pixel-stationary in
either scroll direction (decision 2) and its oracle case stays replaced (decision 3).

### Consequences

- Good, because a toggle, a reveal's tick or a first answer above the viewport leaves the top
  row where it was at every frame of an animation, also in a frame that scrolls.
- Good, because the list and the tree share one owner, so a rule about a refusal, a panic or a
  stopped pass is decided once and tested through both.
- Good, because a correction survives the pass that asked for it. ADR-0054's divergence, a
  degraded pass dropping a drained correction, is closed for every sliver that returns one.
- Good, because the measurement reads the `RevealMap` the layout already builds: a row's place
  is `O(log n + R)` and the row at an offset `O((log n + R) log n)` for `R` reveals, at most
  `MAX_TREE_REVEALS` (32), with no record kept per edit or per tick. A layout takes one point
  and measures it at most twice.
- Bad, because a failed layout followed by a scroll to another row gives up the failed
  layout's changes (§3): the content under that row moves by what the edits above it added.
  Keeping it would need the rows as they lay before the failed layout, a second copy of the
  index.
- Bad, because `row_of` costs the roster `O(n)` the first time a revision is asked, and a
  delegate that does not implement it keeps nothing in place across a reset.
- Bad, because a sliver between the tree and its viewport has to hand its child's correction
  on: one that drops it loses the correction, as it does for every lazy sliver.
- Bad, because `Virtualizer::splice` still takes an anchor and computes a correction that no
  sliver reads, and the frozen `flui-rendering` still states the splice sum as the rule in five
  places: its `ARCHITECTURE.md` ("Lazy-sliver scroll correction", which also says no sliver
  calls `splice`), the module documentation of `virtualization`, and the docs of
  `AnchorCorrection`, `SplicedAnchor` and `Virtualizer::splice`. Its test
  `a_splice_correction_is_applied_before_the_next_query` holds an order at the index that no
  sliver follows. `docs/gaps.md` ("flui-rendering documents a splice's correction as the scroll
  correction of an edit") holds that debt until the next change to the crate.
- Neutral, because the scroll protocol is unchanged: the viewport applies a correction and lays
  out again in the same pass, as ADR-0051 decided.

### Confirmation

Rows of `crates/flui-objects/tests/render_object_harness.rs`, in
`tests/harness/tree_sliver.rs` (`family_tree_sliver`):

- §1: `harness_tree_sliver_a_toggle_above_the_viewport_keeps_the_top_row_in_place` (four rows
  inserted above the top row move the offset by their 200; a block inserted at `t = 0` moves
  nothing, where the splice sum would move it by 100; revealed by half it moves it by 50; a
  removal that takes the top row lands the viewport's leading edge on the row after it, from
  the removed row's start and from 25 px into it; a jump in the frame of an edit keeps
  the row it lands on; inserted rows show at the sliver's start; scrolled past the tree, a
  removal keeps the sliver after it in place),
  `harness_tree_sliver_a_change_in_a_frame_that_moves_the_offset_keeps_the_top_row` (an edit and
  a reveal's tick in a frame that scrolls, and an edit in a frame where a sliver above grows),
  `harness_tree_sliver_keeps_the_top_row_in_place_when_rows_above_are_first_asked` (a mount at an
  offset lands there, and a walk's first answers are measured on the rows as laid out under a
  half-revealed block) and
  `harness_tree_sliver_a_removal_of_the_tail_with_the_top_row_lands_on_the_new_end` (from the
  removed row's start and from 25 px into it).
- §2: `harness_tree_sliver_a_correction_outlives_the_pass_that_asked_for_it` (a correction
  applied in an attempt whose pass then degrades, and in one whose pass then fails, is at the
  offset the next frame lays out), the stopped-pass case of the toggle row above, and
  `harness_viewport_applies_a_correction_once_when_the_layout_after_it_fails` (a sliver that
  returns a correction and fails at the corrected offset is served its last geometry in the
  frames after, and neither viewport applies the correction again).
- §3: `harness_tree_sliver_a_walk_that_fails_owes_what_its_answers_moved` (a refusal in the
  walk, a panic in the walk, a refusal after it) and
  `harness_tree_sliver_a_failed_layout_keeps_its_row_while_the_offset_names_it` (an offset inside
  the kept row, one that names another row, and under a half-revealed block an offset past
  the kept row's start at which the row before it showed, and one past the next row's start at
  which the kept row still showed).
- §4: `harness_tree_sliver_a_replaced_roster_keeps_the_top_row_it_still_holds` (another roster,
  another extent, an outrun log, a row the new roster does not hold) and
  `harness_tree_sliver_a_replaced_roster_owes_nothing_of_the_rows_it_replaced` (also for a point
  on the rows' end, for which the new roster is asked for no row).

The same owner through the list (`tests/harness/varied_extent.rs`, `family_varied_extent`):
`harness_varied_extent_list_keeps_the_point_it_shows_across_an_interrupted_change` holds §1 to
§3 for answers asked again, with the correction the offset cannot hold and a walk's answer for
the last row under a viewport scrolled past the list, and
`harness_varied_extent_list_lands_a_jump_made_in_the_frame_of_an_invalidation` holds a jump in
the frame of a change.

Through the widget and a real scroll position (`crates/flui-widgets/tests/tree_sliver.rs`):
`a_toggle_above_the_viewport_keeps_the_top_row_at_the_top_through_its_animation` reads the top
row's place and `ScrollController::pixels` at every step of an expansion and a collapse, and
`a_new_roster_keeps_the_row_at_the_top_by_its_node` holds §4 for a new extent rule and for
seventy expansions in one handler, more than the roster's log keeps.

No test counts the index's queries: the cost in "Consequences" is read from the complexities
`reveal.rs` states for `RevealMap::row` and `RevealMap::index_offset_at`, and a change that
makes either linear in the rows is found by reading, not by a gate.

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
  order of events where the rules disagree.
- Bad, because the adjusted sum is the measured move computed the long way: once correct it
  equals the measurement, with more code to keep correct.

### 3. The measured move, owed by a tree-private owner at the offset it was recorded at

The owner records the shown row after each walk, with the scroll offset it is valid at. An edit
is corrected only by a layout at that offset, and a correction once returned stays owed until a
layout at the corrected offset shows it applied.

- Good, because the number is the measured move, right at every step of a reveal.
- Bad, because the offset is used as a ticket for a move that does not depend on it: an edit or
  a reveal's tick in a frame that also scrolls, or in which a sliver above changed its extent,
  finds another offset and is not corrected, so the top row jumps whenever the user is scrolling
  while the tree animates.
- Bad, because "a layout at the corrected offset" is not proof the correction was applied: the
  viewport lays out at the corrected offset in an attempt whose pass it then discards, the
  sliver stops owing, and the next frame is laid out at the old offset.
- Bad, because the list's `AnswerSettlement` already owns the same rule in the same crate: two
  owners decide a refusal, a panic and a stopped pass twice, and the copies drift.
- Bad, because a point recorded after the walk is lost when the walk panics.

### 4. The measured move of the row the layout's own offset names, by the shared settlement

- Good, because it is exact at every step of every reveal, for an edit, a tick and an answer
  alike, from one record that a list and a tree share.
- Good, because no state has to match across layouts: the point is taken and returned inside
  one layout, and a layout that does not return leaves it where a panic cannot skip it.
- Good, because the viewport, the only party that knows what became of a pass, is the one that
  keeps a correction.
- Bad, because it needs the layout's reveal map before the walk, so the correction is taken at
  the next layout, not at the edit; the viewport's correction pass already runs there.
- Bad, because the splice's own correction is left unread: `flui-rendering` keeps an API output
  and five records of the rule this replaces until its freeze lifts.
- Bad, because a failed layout followed by a scroll to another row cannot be measured (§3).

### 5. A reveal at paint time

The index holds every row at its final extent from the moment of the toggle. Paint, hit testing
and semantics displace and clip the rows of an animating block, as Compose's item animations do
after its measure pass (below).

- Good, because the rows then lie at the index's offsets, so the splice sum of option 1 is
  exact, in `O(log n)`, with no settlement, no `RevealMap` query in layout and no `LaidRows`.
- Bad, because the sliver's scroll extent and the place of every sliver after it change by the
  whole block at the toggle, while the block is still drawn closed: the content after the tree
  jumps, or is displaced at paint too, which is a second layout kept in paint.
- Bad, because paint, hit testing and semantics each have to apply the same displacement to the
  rows after the block, in the tree and in every later sliver, where one layout result serves
  all three now.
- Bad, because an expand above the viewport would correct the scroll offset by the whole block
  at once while the rows on screen are still displaced by it, so the top row is held only by two
  numbers that have to cancel in every frame.

### 6. An item-relative scroll position

Compose holds its lazy list's position as the first visible item and the offset into it
(`LazyListScrollPosition`, fields `index` and `scrollOffset`), restores that item by key after
an edit above it (`updateScrollPositionIfTheFirstItemWasMoved`), and records it from each
measure result (`updateFromMeasureResult`). Its item animations run after the measure
(`LazyLayoutItemAnimator`) and do not feed the position. These are read at the `androidx-main`
head of `androidx/androidx` on 2026-12-08 and cited by name: no commit could be pinned from the
session that read them, so no line numbers are given. GPUI's
`ListOffset { item_ix, offset_in_item }` is the same shape (ADR-0051, "Market evidence").

- Good, because the shown row is stationary under any change above it by construction, with no
  correction pass.
- Bad, because FLUI's scroll protocol is absolute pixels: `ScrollPosition.pixels`, nested
  scrolling (ADR-0209) and every sliver's geometry read it, and changing it is a change to the
  frozen `flui-rendering` and every viewport and sliver.
- Bad, because Compose's anchor is the item's laid-out place, not an animated one. A tree
  reveal is layout (the drivers), so FLUI would still need the measurement on the rows as laid
  out to restore that position under a reveal.

### 7. No correction for a structural edit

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
- The code: `crates/flui-objects/src/sliver/answer_settlement.rs` (the owner),
  `sliver_tree/mod.rs` (`lay_out`, `splice`, `replace`), `sliver_tree/reveal.rs`
  (`RevealedRows`), `sliver_tree/roster.rs` (`TreeRowDelegate::row_of`) and
  `viewport/core.rs` (`keep_corrections`); the rule as the crate states it is in
  `crates/flui-objects/ARCHITECTURE.md`, "A tree sliver lays out a roster's rows and keeps the
  shown row in place".
- Revisit when the scroll protocol is next opened (the render-scaling freeze lifts): an
  item-relative position (option 6) would remove the correction pass, and the measurement on the
  rows as laid out would become the way that position is restored under a reveal.
