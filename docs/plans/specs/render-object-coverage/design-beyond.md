# render-object-coverage: design, beyond Flutter (W19–W26)

- **Status:** Approved by the owner on 2026-11-25 (the decisions in design.md stand as recommended); tasks in progress, see tasks.md
- **Date:** 2026-11-25
- **Base:** `main` @ `fcab477`
- **Overview, shared seams, ADR list, decisions:** [design.md](design.md); requirements:
  [requirements.md](requirements.md) (R19–R26); tasks: [tasks.md](tasks.md)

Render-layer primitives Flutter's library does not have. Each was judged, and each adopted one
is designed to the depth of a parity item.

Statements about FLUI code were read at `fcab477`. Statements about Compose, SwiftUI, CSS, WinUI,
Qt and community packages are recollections, not checked against their sources or trackers
([design.md](design.md), "Unverified"). They choose what to test; nothing is built on one.

## The bar

A candidate is adopted when all four hold:

1. **Authors reach for it and Flutter makes them work around its absence**: a community package
   exists for it, or the catalogs rebuild it by hand more than once.
2. **Composition does not reach it without a known defect**: the result needs a parent that
   measures all children, or one answer that paint, hit testing and semantics share.
3. **It lands on a seam FLUI has or this spec builds anyway**, not on a new one of its own.
4. **Its cost and its pitfalls are known**, and it edits no frozen crate, or it shares a gated
   change another item already needs.

| Candidate | Verdict | Item | Reason in one line |
|-----------|---------|------|--------------------|
| Geometry and visibility observers | Adopt | W19 | A leader watch reports its leader's size, origin, transform into the window and paint clip; answers `SizeChangedLayoutNotifier` without notifications |
| Sticky rows in a lazy list; group-scoped pinning | Adopt | W20, R7 rows | The most asked-for list feature; rides the offset index and one index the lazy element keeps outside the band |
| Grid over a shared track module | Adopt (subset) | W21 | The largest layout primitive Flutter lacks; `RenderTable` already holds half the algorithm |
| Wrap that stops, with an indicator | Adopt | W22 | `RenderToolbarItems` already has the rule; the shown answer hides the rest |
| One placement policy for floating children | Adopt | W23 | Two bespoke delegates on `main`, with tooltip and dropdown still to come |
| First that fits | Adopt | W24 | Small, and the shown answer makes "the others are hidden" free |
| Per-item scroll effects | Adopt (gated by its seam) | W25 | Second user of the sliver transform seam the wheel needs anyway |
| Blend group and widget mask | Adopt (gated) | W26 | One layer kind, decided in the same ADR as the filters |
| Child-declared scroll snap | Defer | — | `SnapPolicy` is already an open trait with three implementors |
| Typed `Layout` trait | Defer | — | Rewrites how multi-child boxes are declared; its delegate lives in a frozen crate |
| Masonry sliver | Defer | — | Needs a lane index beside the offset index; do after the varied-extent list has users |
| Multi-slot build during layout | Defer | — | An ADR that generalises ADR-0017; `LayoutBuilder` covers most uses |
| Flex shrink, basis, wrap with grow | Defer | — | Wanted by web ports, blocks nothing |
| Sticky box in a plain scroll view | Defer | — | Needs the scroll offset in paint; the lazy form covers lists |
| Balanced text wrapping | Defer | — | After the inline-children seam settles `RenderParagraph` |
| Inset host for an overlaid bar | Defer | — | A composition over W19 first; a layout only if the one-frame lag shows |
| Split view | Defer | — | A catalog widget |
| Viewport-relative sizing | Defer | — | `LayoutBuilder` outside the scroll view answers it |
| Alignment guides, last baseline | Reject for now | — | A render-protocol change in a frozen crate |
| Public pluggable lazy layout | Reject | — | Exposes the request strategy; the shared walk is the internal form |
| Lazy wrap | Reject | — | Only worth it as a user of the item above |
| Overlapping slivers, animated paint extent | Reject | — | `DecoratedSliver`, groups and the tree's reveal cover the uses |
| Recycling by content type | Reject | — | No profile shows creation cost; recycling brings stale state |
| Constraint-solver layout | Reject | — | A package over a layout trait, not core |
| Lookahead layout, `content-visibility`, user shaders, subgrid and dense placement, multi-column and floats | Reject | — | "Rejected" below |

Each adopted item is independent of the other seven in what it offers. Striking one strikes its
requirement, its section here and its tasks. One piece is shared and outlives a strike: the
single commit of a lazy sliver's shown answer, which W20 and W25 both join
([design.md](design.md), "Seams more than one item uses").

## W19. Geometry and visibility observers

- **What exists.** `LeaderWatch`
  (`crates/flui-rendering/src/pipeline/owner/leader_watch.rs`): `PipelineCell::watch_leader`
  returns a watch on the leader that publishes under a `LayerLink`. The pipeline owner
  compares every live watch against each applied `SceneVersion` and, when the leader's
  `LeaderGeometry` (its size, origin, transform into the window and paint clip) changed by more
  than rounding, queues one post-frame delivery to the watch's
  listeners. A leader is a `RenderLeaderLayer` (`flui-objects`, `proxy/leader.rs`). The
  selection handles of both text widgets and a plugin hook listen to one. There is no public
  leader widget.
- **Shape** (`crates/flui-widgets/src/observe/`). Both observers wrap their child
  in a leader of their own and hold a watch on it, taken in `create_state`:
  - `GeometryObserver::new(on_change, child)` reports `ObservedGeometry { size, origin }`:
    the child's size and its top-left corner in the window in logical pixels, the watch's origin
    divided by the pipeline's device pixel ratio (the watch reads it in device pixels). It
    needs nothing below `flui-widgets`.
  - `VisibilityObserver::new(on_change, child)` reports `ObservedVisibility { fraction,
    visible_rect }` when the fraction crosses one of its thresholds: `.thresholds(..)`, a
    short validated list in `0.0 ..= 1.0`, by default the one crossing between nothing shown
    and something shown; `.margin(..)` grows or shrinks the clip the fraction is taken
    against, so a list can start loading before a row appears. This is the report an
    intersection observer gives, and it cannot fire once per frame of a scroll unless the
    application asks for a threshold per frame.
- **What the visibility observer reads.** `LeaderGeometry` carries the transform of the
  leader's chain into the window and its paint clip, cut by the window, in logical pixels,
  every value the device value divided by the ratio. `SceneVersion::leader_placement` reads
  them over the chain a follower resolves (ADR-0276's `LeaderClip::Hide`), and gives no
  placement where a clip on the chain has no rect on the surface (not finite, or partly behind
  the eye of a perspective), so the observer reports zero there rather than an unclipped
  child ([design.md](design.md), "Decisions for the owner", 17).
- **Delivery.** The watch's listener holds a `Weak` to the state's cell and reads the current
  `on_change` there, so a rebuilt observer calls what it was rebuilt with, and runs it through
  `flui_foundation::panic::commit`. The watch clears its queued mark before its listeners run,
  so a callback that panics is contained and the next change is delivered; the panic stops
  that frame's post-frame lane, and the deliveries queued after it run in the next frame,
  which the lane asks for. A delivery reads the watch when it runs, so the geometry observer
  keeps the geometry it last reported and the visibility observer the fraction it last
  reported, and each runs nothing when a delivery the panic put off finds the same report again
  (`crates/flui-widgets/ARCHITECTURE.md`, "An observer keeps what it last reported"). Dropping
  the watch with the state ends delivery. An observer whose
  child does not move runs no callback in a frame; its leader is still a layer an
  animation's composited-layer update in the same boundary copies, with a pass over every live
  watch on each applied scene, a cost that grows with the observers ([gaps.md](../../../gaps.md),
  "A composited-layer update copies every observer's leader in its boundary").
- **The fraction.** The child's box is mapped through the chain's transform; the fraction is
  the area of that shape's bounding rectangle inside the clip, grown by the margin, over the
  bounding rectangle's area. Under a rotation it is therefore a bounding fraction, which the
  report's documentation says. A leader no frame has painted yet reports nothing, one that was
  painted and then is taken offstage reports zero, and a row a lazy list drops disposes its
  observer, which reports nothing more. An edge of the clip within rounding of an edge of the
  child is that edge, so a child flush with its clip reads whole and one that only meets it
  reads nothing at any ratio. Siblings painted over the child are not counted: the
  documentation says "not clipped away", never "seen". A rebuild with other thresholds or
  another margin queues a read after its frame.
- **A hidden window.** A presentation that is minimised or hidden draws no frame, so no
  scene is applied and the last report stands; the frame drawn when it shows again reports only
  what changed meanwhile. The documentation says so and names what to combine it with, the
  application's lifecycle state (`flui_scheduler::AppLifecycleState`).
- **Feedback.** A callback that changes layout causes a frame, and the frame's scene a new
  comparison. An application whose callback converges settles; one that does not is a loop
  of its own making, one report per frame, never a spin inside a frame.
- **No render object.** Nothing is added to `flui-objects`.
- **Replaced forms.** None in code. It is FLUI's answer for `SizeChangedLayoutNotifier`
  (requirements, "What is not here"): a typed callback, not a notification.
- **Not included.** The rectangle in a named ancestor's space (an application subtracts two
  reports), throttling, dwell time ("half visible for a second") and occlusion: policy an
  application builds on the report.
- **Pitfalls elsewhere.** Checked: Compose documents `onGloballyPositioned` as invoked "when
  the global position of the content may have changed", at least once when the coordinates
  are available (`OnGloballyPositionedModifier.kt`), so an application cannot read a call as
  a change, and its newer `onLayoutRectChanged` modifier (`registerOnLayoutRectChanged` on a
  node, `OnLayoutRectChangedModifier.kt`) takes a throttle and a debounce, 64 ms by default,
  for high rates of change such as a scroll; FLUI reports a change alone. Flutter's
  `SizeChangedLayoutNotifier` reports a size change from inside `performLayout` and skips the
  first size, its comment says, so as not to loop as the `SizeObserver` before it did; FLUI
  reports after paint, the first frame included, and a callback that writes causes one frame
  per report. Flutter's
  tracker records a `LayerLink` whose leader moves to another render object within a frame
  (flutter/flutter#95974, #96959, seen as search results only), which the observer's
  global-key move in `a_geometry_observer_reports_where_its_moved_or_shown_subtree_lands`
  pins. Recollection, for the visibility observer: the `visibility_detector` package's 500 ms
  timer, which leaks into tests; a fraction that ignores occlusion read as "seen".
- **Alternative: read `presented_placement` after every frame and compare.** Ungated, and a
  read per observer on each frame of an animation, about what the owner's pass costs each
  watch on each applied scene; what differs is a registration per observer on every frame,
  where the owner's pass queues a delivery only for a leader that changed
  ([design.md](design.md), "A value a frame decided reaches a widget on a change").
  Rejected.
- **Alternative: a render proxy that records its size into a cell in layout,** like
  `LayoutConstraintsCell`. Cheap for size; it cannot see a position that changes without its
  own layout (a scroll). Rejected.
- **Alternative: build the notification layer** (`NotificationListener`, senders). It is the
  gap "The notification transport has no production listener or sender"; scrolling is heard
  through `ScrollListener` over `ScrollObserverScope` (`scroll/scroll_observer.rs`, module
  documentation), and geometry does not bubble. Rejected here.

## W20. Sticky rows in a lazy list

- **What exists.** `RenderSliverList` runs on `walk_virtualizer_band`; the geometry reports a
  scroll obstruction. A section per sliver in a `SliverMainAxisGroup` already works (R7's
  group rows) and costs a sliver per section. `PinnedChildren` (ADR-0265) keeps a lazy child
  built outside the band, and it is not the mechanism for a stuck header: by ADR-0265 §2 a
  pinned child is neither painted nor hit and its extent enters nothing. The lazy element
  keeps a child outside the band through two checks that read the children a keep-alive
  lease holds (`crates/flui-view/src/element/sparse_children.rs`): the reconcile carries a
  keyless resident outside the band over without rebuilding it unless it is held, and
  `retain_band` exempts the held children from eviction. A build request for an index
  outside the band is skipped (`sliver_adaptor.rs`), so a header whose row has left the band
  is evicted today and cannot be asked back.
- **Shape.** A mode of the two lists on the shared walk (`RenderSliverList`,
  `RenderSliverVariedExtentList`), in a module of its own, `sliver/sticky_rows.rs` *(proposed)*:
  - `StickyRows` *(proposed)*: the header indices, strictly increasing, built by
    `StickyRows::try_new` and shared by `Rc`. The header at or before an index is a binary
    search.
  - After the walk places the band, the module finds the header `h` for the first visible row
    and the next header `n`. Its stuck position is its natural offset, raised to the leading
    edge of the viewport (after any overlap), and lowered so that it ends where `n` begins.
    That position is committed as the child's paint offset in layout.
  - *One set of children kept outside the band.* `LazyMultiBoxRender` gains
    `kept_outside_band(&self) -> Option<usize>` *(proposed, default `None`)*: the one index
    the last layout wants built though it lies outside the band. Once per service pass the
    manager forms the kept set from the held children and that index, and resolves it to
    the resident elements before the reconcile; an index with no resident (after a jump)
    stays an index. The reconcile, the eviction and the build admission, which today skips
    every request outside the band, read that set and nothing else. A stuck
    header whose builder changed is therefore rebuilt like a row in the band, and a keyed
    header that the reconcile moves to another index is the same kept element afterwards and
    is not evicted there.
  - *One rule lays the stuck header out.* In a pass where `h` lies outside the band the
    sliver lays out its pinned children without `h`, whether or not `h` also holds a lease
    (it has focus), and the sticky rule alone lays `h` out, positions it, stores its extent
    in the index with the anchor correction `set_measured` returns, and adds its part. The
    order is the one commit of [design.md](design.md): band, pinned, sticky, effect. A header
    that is both stuck and focused is shown, which includes published; when another header
    takes over it is a pinned child again for as long as its lease lasts. ADR-0265 §2 speaks
    of pinned children outside the band and keeps its text: for a list with sticky rows the
    band is the contiguous band and the kept index, which the record in
    `crates/flui-view/ARCHITECTURE.md` states.
  - The stuck header is the last part of the list's pass, so it paints over the rows, is hit
    before them and is read where it is painted.
  - The list's geometry reports the stuck header's extent as its scroll obstruction, and the
    list's own answer for "the offset that reveals row `i`" subtracts it.
- **Placement animations.** The stuck header takes no part in the list's `Placement` track: its
  offset is the sticky rule's, so an insert above it does not slide it.
- **Limits, stated in the documentation:** one level pins; the fixed-extent list and the grid
  keep walks of their own and are not covered.
- **Widgets.** `SliverList` and `SliverVariedExtentList` gain `.sticky_rows(..)`; `ListView`'s
  builders pass it through. The lists' configurations in `sliver_adaptor.rs` carry the
  `Rc<StickyRows>`, so `ListConfig` stops being `Copy`.
- **Crates.** `flui-objects`, `flui-view` (the trait method, the manager's kept set and its
  three readers, the configurations), `flui-widgets`. No frozen crate. The kept set is
  recorded in `crates/flui-view/ARCHITECTURE.md`.
- **Alternative: make the header an ADR-0265 pinned child.** It would change that ADR's rule
  for one caller: a pinned child would sometimes paint and take hits. Rejected.
- **Alternative: honour the kept index in eviction and admission only.** The reconcile then
  freezes a keyless stuck header at its old content and evicts a keyed one that moved.
  Rejected.
- **Replaced forms.** None; the group form stays for sections that are slivers of their own.
- **Pitfalls elsewhere (recollection).** Compose's `scrollToItem` landing an item behind the
  sticky header; sticky headers flickering with item placement animations; SwiftUI pinning one
  level only.
- **Alternative: a separate `RenderSliverSectionList`.** A third measured lazy list for one
  feature, with the offset index, the retain band and the pinned rule again. Rejected.
- **Alternative: only the group form.** Ten thousand sections are ten thousand slivers, and an
  index across sections is the application's arithmetic. Kept for what it is good at; not the
  answer for a contacts list.

## W21. Tracks and a grid

- **What exists.** `RenderTable` (`layout/table.rs`) sizes columns with `tracks::resolve` from
  `TrackSize`: fixed, flex, intrinsic with an optional flex, fraction of the available width,
  and the maximum and minimum of two. It has no spans and no placement.
- **The track module** (`layout/tracks.rs`, built):
  - `TrackSize` has the six variants and the `serde` derive, under the name CSS Grid gives a
    track's size. It is the one track type: `RenderTable`, `Table` and flui-material's
    `DataColumn::column_width` take it.
  - `resolve(tracks, gap, min_extent, max_extent, query) -> RenderResult<Vec<f64>>` is the
    table's width algorithm moved, and `intrinsic_extent(tracks, gap, kind, query)` the sum its
    intrinsic widths take. `query(track, kind)` answers the largest intrinsic extent of a
    track's content, which the table computes over the column's cells. The gaps between tracks
    come out of the room before the tracks share it; the table passes 0, and the grid's rows
    pin it. `RenderTable`'s rows are the proof that nothing changed.
  - A `Fraction` is a share of the maximum less the gaps, as CSS's `fr` shares what the gaps
    leave: `[Fraction(0.5); 2]` 10 apart under 100 are 45 each and fill the grid. A share of
    the whole maximum would overflow by the gaps whenever the fractions sum to one, which is
    what a caller who writes halves means. The table passes no gap, so its fractions are
    unchanged.
  - `minmax(min, 1fr)` of CSS is `TrackSize::max(min, TrackSize::Flex(1.0))` as the table
    already evaluates the combinator: the width is the larger of the two and the flex is
    carried over.
- **`RenderGrid`** *(`layout/grid.rs`)*, `Arity = Variable`:
  - *Configuration.* Column tracks, row tracks, the size of tracks added implicitly (content
    by default), a gap per axis, the default alignment in a cell, the text direction.
  - *Per child.* `GridParentData`: an optional start column and row, a span on
    each axis (at least one), an optional alignment. `GridCell` is the `ParentDataView` that
    writes it.
  - *Placement.* Children that name a cell are placed first; two that overlap are a layout
    error, which names its two children in a `tracing` warning (layering is `Stack`'s job,
    inside a cell). The rest take the next free cell in row order, a spanning one the next free
    run. No dense packing: the visual order never departs from the child order, which is the
    reading and focus order.
  - *Sizing.* Columns first: a content track takes the widest single-span child's intrinsic
    width; a spanning child that crosses a content track, the narrowest spans first, divides its
    excess over its tracks and gaps equally among the tracks it spans that can grow (content or
    flex), and each content track keeps its share (a flex track grows only with the free room;
    a fixed or fraction track keeps its size, so a child spanning only those overflows); then
    `resolve` distributes the free width. Rows second, with column widths known: a content row
    takes the tallest child at its resolved width. Flex tracks on an unbounded axis are a
    layout error, and so are an axis's tracks and gaps that sum past the largest finite length
    (a gap of `1e308` between three tracks), in the layout, the dry layout and the intrinsic
    sizes. A child's offset is held to the finite range, so no cell, offset or size the grid
    publishes is infinite. A negative or NaN length or fraction, and a flex factor that is
    negative or not finite, is zero in `TrackSize::extent`, for the table too.
  - *A blocked row is jumped.* A row the placement cursor scanned from column 0 and found
    blocked at every column sends it to the lowest end of what blocked it, so a deep span over
    every column costs one step, not a probe per row.
  - *A flex track has no content floor.* `TrackSize::Flex` is the table's: a child wider than
    its share overflows its cell and the grid clips it through its `OverflowClip`. The floor is
    asked for explicitly, `Intrinsic { flex: Some(1.0) }`. CSS's implicit `min-width: auto` is
    the opposite default and its best-known surprise.
  - *Intrinsics and dry layout* run the same resolution over the children's intrinsic and dry
    sizes.
- **Not included, and why.** Subgrid (doubles the algorithm); named areas (sugar over explicit
  cells); dense packing (reading order); baseline alignment across a row (a second pass over a
  row's children; added when a caller needs it); overlapping cells.
- **Widgets.** `Grid::new(children).columns(..).rows(..).gap(..)`, `GridCell::new(child)
  .column(..).row(..).column_span(..).row_span(..)`.
- **Crates.** `flui-objects`, `flui-widgets`. `GridParentData` is defined in `flui-objects`:
  `ParentData` is a public trait and a child's offset is stored through `position_child`, not in
  the parent data. It is the first parent-data type outside `flui-rendering`; the harness seeds
  only that crate's types at mount, so the grid's rows write it after mount
  ([gaps](../../../gaps.md#the-render-object-harness-seeds-no-parent-data-type-defined-outside-flui-rendering)).
- **Later users.** A lazy table on W16's viewport resolves its column widths with `resolve`.
- **Pitfalls elsewhere (recollection).** CSS: a share with a content minimum that overflows; a
  row height that depends on a width resolved in the wrong pass; dense placement and reading
  order. SwiftUI: a cell that asks for infinite width stretches every column.
- **Alternative: keep `TableColumnWidth` and add a `TrackSize` beside it.** Two types with one
  meaning and two resolvers to keep equal. Rejected.
- **Alternative: add spans to `RenderTable`.** A table is rows of cells with borders and a
  per-cell vertical alignment; placement by cell and row tracks are a different object.
  Rejected.
- **Alternative: the full CSS algorithm** (min-content and max-content contributions, intrinsic
  size keywords, fit-content). Most of its length serves features left out above. Rejected for
  the first form; `TrackSize` is `#[non_exhaustive]`.

## W22. A wrap that stops and shows what is left over

- **What exists.** `RenderWrap` (`layout/wrap.rs`, 929 lines) lays every child out in runs.
  `RenderToolbarItems` (`layout/toolbar_items.rs`) treats its last child as an overflow button,
  takes the longest leading run that fits with the button held back, hides the left-over
  children from paint, hits and semantics, and writes the count to a `ToolbarItemsSplit` the
  widget reads after the frame. Its documentation says a `RenderWrap` cannot do this.
- **Shape.**
  - The run rule moves to `layout/leading_run.rs` *(private)*: given the children's
    main-axis sizes, the spacing, the available extent and a reserve, the number that fit.
    `RenderToolbarItems` calls it and its rows stay green.
  - `RenderWrap` gains `max_runs: Option<NonZeroUsize>` and `indicator: bool` (the last child
    is the indicator, the toolbar's convention). With both set and children left over, the
    last allowed run is split by the rule with the reserve held for the indicator, and the
    indicator is placed after it.
  - What a layout shows (the leading children and the indicator) is the wrap's own record,
    cleared when a layout starts and written once the walk accepts its size, which paint, hit
    testing and the semantics visit read; `SliverParts` is a sliver's record. The hidden
    children and, when everything fits, the indicator are not in it.
  - Each layout whose runs read no stand-in writes a `WrapSplit` (the shown count and the
    hidden count), the form of `ToolbarItemsSplit`, before it writes any other record, so a
    wake that panics leaves the wrap as the layout began it. The runs read the children up to
    the first one past the last run kept and the indicator, laid out right after that child,
    so a hidden child after them that stays poisoned holds nothing back.
- **Who relabels the indicator.** A value written in layout wakes nobody:
  `ToolbarItemsSplit` is an `Rc<Cell<..>>` with no notifier, and the toolbar's widget
  rebuilds only when its controller does. `Wrap` with an indicator is therefore stateful. Its
  state owns the `WrapSplit` and installs a wake on it; the split runs the wake when either
  count a layout commits differs from the last
  ([design.md](design.md), "A value a frame decided reaches a widget on a change"), and the
  next frame builds the indicator with the new count. The shown count is in the change because
  the rebuild also keeps each hidden child out of focus and stops its tickers, which follows
  the shown count where the hidden count stays (a child removed among the shown ones). A
  layout that changes nothing wakes nobody, and a `Wrap` without an indicator stays stateless
  and has no wake.
- **The loop, and the rule that ends it.** The indicator's label depends on the hidden count,
  and the count depends on the indicator's size. `RenderWrap` holds a reserve and the key it
  was taken under: the constraints, the direction, the spacing, `max_runs`, the number of
  children and the main-axis sizes of the children the runs read, in order, up to the first one
  past the runs kept. The indicator's own size is not in the key, and a layout whose runs leave
  nothing out keeps no reserve. While
  the key is unchanged the reserve is the wider of the indicator now and the stored reserve,
  so a relabel can only widen it; when the key changes the reserve starts again from the
  indicator's size. A wider reserve hides the same number of children or more, so under one
  key the hidden count only grows and is bounded by the number of children: the relabelling
  ends, after at most one rebuild per child and one in the usual case (a label that grew by
  a digit). A label that narrows as more is hidden ("99+") leaves the reserve where it was
  and ends the same way. Each step is a frame, so the label is one frame behind the split
  while it settles and never wrong about a split that has settled. The split is stable at
  the price of a little room, as the toolbar's is, which holds back "the wider of the button
  now and the button of the last collapsed layout".
  An indicator replaced rather than relabelled breaks the premise that its size follows the
  count, so the widget tells the wrap the count it built the indicator with, and the wrap keeps
  the indicator's size last measured for each count and holds the widest of the indicator now
  and the other counts' sizes: a replaced indicator gives up the old one's room as each count
  is measured again. Zero, the count the indicator is built with before the first layout,
  keeps no size, so a label that narrows as more is hidden ("99+") may step back once to the
  count before it; the wrap then keeps that count's wider size, and the count returns and
  settles. An indicator that resizes at one count (an animated label) moves only that count's
  size, and the size a count held when the split moved past it keeps the split there,
  so the split settles once the indicator does.
- **Documents.** The module documentation of `toolbar_items.rs` ("That is what a `RenderWrap`,
  an offstage child or a layout delegate cannot do") and the mapping decision "A toolbar row
  hides…" in `crates/flui-objects/ARCHITECTURE.md` ("An offstage child, a `RenderWrap` or a
  layout delegate cannot hide a child by what layout decides") are rewritten in the same
  change: a wrap with `max_runs` now can, and the toolbar remains for its expanded forms.
- **The objects stay separate.** The toolbar's expanded state (a column, more columns, runs) is
  its own; `RenderOverflowBar` switches the whole axis. They share the run rule and the shown
  answer, not a type.
- **Widgets.** `Wrap` gains `.max_runs(..)` and `.overflow_indicator(|hidden| ..)`.
- **Crates.** `flui-objects`, `flui-widgets`.
- **Pitfalls elsewhere.** Compose's `FlowRowOverflow` (Foundation 1.7.0, deprecated in 1.8.0
  as "no longer maintained",
  [reference](https://developer.android.com/reference/kotlin/androidx/compose/foundation/layout/FlowRowOverflow))
  hands its indicator the shown and the total item count through its scope, and for
  `expandOrCollapseIndicator` evaluates both indicators before layout and takes their maximum
  intrinsic size, so the room is taken before the count it labels is known.
- **Alternative: build the indicator during layout** (ADR-0017), so its label is exact in the
  frame. A build-during-layout fixpoint under every chip group; the post-frame label is one
  frame late on a change of the count and never wrong in the split. Rejected.
- **Alternative: a `max_items` limit.** It is a slice of the children, which the application
  can take before building. Not offered.

## W23. One placement policy for a floating child

- **What exists.** The popup menu (`crates/flui-widgets/src/popup_menu.rs`) and the selection
  toolbar (`crates/flui-widgets/src/text/selection_menu/toolbar.rs`) both place through
  `AnchoredLayout`; neither keeps a delegate of its own. A layout delegate's methods take
  `&self`, and a delegate is made anew on each build. No tooltip, dropdown or autocomplete
  exists yet; each is a further caller of the same delegate.
- **Shape** (`crates/flui-widgets/src/overlay/placement.rs`):

  ```rust
  #[non_exhaustive]
  pub enum PlacementSide { Above, Below, Start, End }

  /// What happens when the child fits on no listed side.
  #[non_exhaustive]
  pub enum NoFit {
      /// The child keeps its size and may cover the anchor.
      Overlap,
      /// The child is limited to the roomiest listed side, so it always fits there.
      Shrink,
  }

  /// Where the child stands along its side; a start or end alignment hangs from the
  /// anchor's other edge where the child would run past the area.
  #[non_exhaustive]
  pub enum PlacementAlignment { Start, Center, End }

  /// Built by `new(preferred)` and `fallback`, `alignment`, `gap`, `margin`, `no_fit`.
  pub struct AnchoredPlacement { /* sides in order, alignment, gap, margin, no_fit */ }

  #[non_exhaustive]
  pub struct Placed {
      pub offset: Offset,
      pub side: PlacementSide,
      /// Whether the child's rectangle overlaps the anchor's, computed from the two.
      pub covers_anchor: bool,
  }

  impl AnchoredPlacement {
      /// The largest size the child may take, before a side is known.
      pub fn limit(&self, anchor: Rect, area: Rect, direction: TextDirection) -> Size;
      pub fn place(
          &self,
          anchor: Rect,
          child: Size,
          area: Rect,
          direction: TextDirection,
          current: Option<PlacementSide>,
      ) -> Placed;
  }
  ```

  Pure functions, and one `SingleChildLayoutDelegate` over them, `AnchoredLayout::new(placement,
  anchor, area, direction, memory)`. `limit` and `place` take the reading direction, since the
  room on `Start` is the left or the right of the anchor. The room of one side stays private:
  no caller reads it.
- **The order of the rules, fixed.** A delegate must constrain its child before it knows the
  child's size, and the side depends on that size, so the limit cannot depend on the side
  chosen. `limit` is therefore one of two side-independent sizes: under `NoFit::Shrink`, the
  room of the roomiest listed side, so whatever the child's size it fits there; under
  `NoFit::Overlap`, the area less its margin. Then `place` takes the side: `current` while the
  child still fits on it, unless a side listed before it holds the child with 16 logical
  pixels to spare along its axis; else the first listed side whose room holds the child. Then
  the result is shifted along the side to stay inside the area less its margin.
- **When no side fits.** Only under `Overlap`. `place` takes the listed side with the most
  room and clamps the child into the area; the result is finite and inside the area whenever
  the child is no larger than it. `covers_anchor` is computed from the child's and the
  anchor's rectangles, so a child clamped into a gap beside its anchor covers nothing and
  says so. That is what the popup menu does today, now stated. A caller that must never cover
  its anchor (a tooltip, an autocomplete under a field) asks for `Shrink` and gives its child
  a scrolling body.
- **Stability, and where the side is remembered.** `current` is kept while the child still
  fits on it, so an anchor at the threshold does not flip on every frame, and an earlier side
  takes the child back once it has room to spare, so a toolbar a scroll pushed under the
  selection goes back over it. The delegate cannot hold the side: it is rebuilt each build.
  The popup's state owns a `PlacementMemory` (an `Rc<Cell<Option<PlacementSide>>>`) created
  in `create_state` and hands it to each build's delegate, which reads it before and writes it
  after `place`. It is state only the owner thread touches, written in layout with no user
  code run, and it takes no part in the delegate's `should_relayout`. It lives as long as the
  popup, so a new popup starts with no side. A dry baseline query calls the same delegate
  method as a layout and writes the side too; telling the two apart needs a hook in
  `flui-rendering` (`docs/gaps.md`).
- **The area.** Every caller gets it from one function, `PlacementArea::of(ctx)`:
  the overlay's rectangle less the `MediaQuery` view insets and padding (the keyboard, a
  cutout), which makes the popup rebuild when the keyboard moves. The caller's margin is
  applied on top. No popup subtracts an inset by hand. The insets are measured from the
  window's edges and taken off the overlay's, so an overlay that does not reach a window edge
  loses room it need not (`docs/gaps.md`).
- **Edge cases.** A child larger than the area is placed at the area's start and the result is
  finite. A child whose anchor is outside the area is still placed inside it; no caller hides
  it.
- **Replaced forms.** The menu's and the toolbar's own delegates are gone; the popup menu
  configures the delegate with `NoFit::Overlap`, below then above and a start alignment, the
  selection toolbar with its over-and-under order, gap and margin, and their placement tests
  stay as they were. The toolbar's anchor is the rectangle from the top of the selection's
  start line to the bottom of its end line, reaching down by the clearance of the handle
  under the end, so a toolbar is centred between the x of the selection's two ends rather
  than on its start.
  `packages/flui-cupertino/src/navigation_toolbar.rs` has a type of its own named
  `ToolbarLayout`, a multi-child delegate for a navigation bar; it is another concept and
  stays.
- **Crates.** `flui-widgets` only. No render object.
- **Name.** `Placement` in `flui-objects` is the slide of a lazy list's item, a different
  concept ([design.md](design.md), "Decisions for the owner", 11).
- **Pitfalls elsewhere (recollection).** Popup libraries' flip oscillation and their rules
  against it; the order of size limit and flip; anchors scrolled out of view.
- **Alternative: a limit per side, and a second layout of the child once the side is known.**
  Exact room on the chosen side, and a child laid out twice whose size on the second pass can
  move it to another side. Rejected.
- **Alternative: a render object that reads the anchor through a leader and follower.**
  `Leader` and `Follower` place at composite time, after layout, so the child's size limit
  cannot depend on the side. The policy is a layout input. Rejected.

## W24. First that fits

- **Shape.** `RenderFirstThatFits` (`layout/first_that_fits.rs`), `Arity =
  Variable`, with `FitAxes { Horizontal, Vertical, Both }`, `Both` by default.
- **Layout: each child once per pass, under one set of constraints.** Every alternative but
  the last is laid out, in order, under the *probe constraints*: the incoming ones loosened,
  with the maximum lifted on the chosen axes. The first whose size is finite and within the
  incoming maximum is the choice, and it is shown at that size; it is not laid out again. The
  object's size is that size constrained by the incoming constraints, with the child at its
  top left. The last alternative is never probed: when no earlier one fits it is laid out under
  the incoming constraints, once.
- **Why not probe and then lay out again.** A child that builds during layout
  (`LayoutBuilder`) is rebuilt for each distinct set of constraints it is laid out under.
  Two layouts per pass under two sets rebuild it twice a pass, and the build-during-layout
  fixpoint sees its constraints change on every pass. With one set per child per pass the
  fixpoint settles as it does for any parent, inside ADR-0308's bound. The documentation
  states the consequence: a
  `LayoutBuilder` inside an alternative that is not the last sees the lifted maximum on the
  chosen axes, not the incoming one.
- **A probe is a real layout.** A dry layout would be cheaper and cannot answer for a child
  that builds during layout: `RenderLayoutBuilder::compute_dry_layout` returns zero and
  reports through `tracing::error!`.
- **Shown.** The choice and its baselines are one record of the object, cleared when a layout
  starts and written when the walk accepts the size it returns (`SliverParts` is a sliver's
  record and has no box form). The others stay mounted, so their state survives a switch; they
  are not painted, not hit and not published.
- **Alternatives after the choice** are not laid out in that pass. The pipeline accepts a
  mounted child that a layout skips: a dirty one marks its parent, which skips it again, and
  keeps its flag; `flush_layout` drops a queued entry that has no cached constraints
  (`crates/flui-rendering/src/pipeline/owner/layout.rs`); a relayout boundary is laid out alone
  under the constraints it last had; and paint, hit testing and semantics pass over a child
  whose placement stamp is not its parent's current layout (`RenderState::was_placed_by`).
  A child never laid out has no stamp and reads as placed, so the object's paint, hit test and
  semantics visit read the shown record, as `RenderTheater` does for its offstage entries.
- **A refused probe ends the choice.** The walk refuses a non-finite size and hands the parent
  a zero stand-in, and the context tells only that some layout of the pass was degraded, so
  after such a probe the last alternative is shown; the dry layout does the same at a dry size
  the walk would refuse (not finite, or outside the probe constraints). A probe served from a
  cache that a degraded pass built counts as degraded; an alternative that recovers below a
  relayout boundary is probed again in the frame it recovers in, since the pipeline lays out
  every degraded node above a recovered relayout root.
  A pass whose probe fails commits the last alternative while `flui-rendering` keeps the object
  unsettled (`RenderFlags::LAYOUT_UNSETTLED`), so paint, hits and semantics all skip it until the
  probe poisons or recovers.
- **Intrinsics** are the first alternative's; the dry layout makes the same choice from the
  children's dry sizes while no alternative the layout lays out is degraded (its layout or a
  node in it failed, it is poisoned, or it serves a degraded cache), none of which a dry layout
  sees. With an alternative that builds during layout both inherit
  `RenderLayoutBuilder`'s zero answer and its report, as any parent of one does; the
  documentation says a parent that asks for intrinsics or a dry layout needs alternatives
  that can answer.
- **Documentation states:** an alternative that fills its constraints has no finite size when
  the limit is lifted and never fits; it belongs last.
- **Widget.** `FirstThatFits::new(children).axes(..)`.
- **Crates.** `flui-objects`, `flui-widgets`.
- **Replaced forms.** None. `OverflowBar` is the special case "a row, else a column of the same
  children"; this object chooses between different children.
- **Pitfalls elsewhere.** SwiftUI's `ViewThatFits`, by Apple's documentation, selects the first
  child whose ideal size on the constrained axes fits the proposed size, both axes by default;
  the ideal size of a flexible view is not the size it then takes. The documentation does not
  say which child is shown when none fits, nor whether every alternative is instantiated.
- **Alternative: `LayoutBuilder` and a comparison in the application.** The application must
  know each alternative's size without building it. That is the case the object exists for.
- **Alternative: build only the choice.** State is lost on every switch, and the choice needs a
  build during layout. Offered by `LayoutBuilder` already.

## W25. Per-item scroll effects

- **What exists.** `RenderSliverCarousel` computes a clip per item in layout. The wheel (W15)
  computes a transform per item. Both are single objects; a list has no way to ask.
- **Shape** *(proposed, `sliver/item_effect.rs`)*:

  ```rust
  pub trait ItemEffect {
      fn appearance(&self, progress: ItemProgress) -> ItemAppearance;
      fn should_relayout(&self, old: &dyn ItemEffect) -> bool;
  }

  /// Where the item lies in the viewport: 0.0 at the leading edge, 1.0 at the trailing one.
  #[non_exhaustive]
  pub struct ItemProgress { pub leading: f64, pub trailing: f64 }

  #[non_exhaustive]
  pub struct ItemAppearance { pub transform: Option<Matrix4>, pub opacity: Option<f32> }
  ```

  `ItemProgress::centre()` gives the signed distance of the item's centre from the viewport's,
  in viewport extents, for effects written about the centre. One definition; the two
  conventions other frameworks split over are both derived from it.
- **Where it runs.** The four lazy slivers take an optional `Rc<dyn ItemEffect>`. After a
  layout places the band, the effect is evaluated for each placed child as one step of the
  single function that builds the sliver's parts ([design.md](design.md), "One commit per
  layout"): band, pinned, sticky rule, effect, one commit. The effect does not commit, and it is not
  applied to a stuck header, whose part the sticky rule has already placed over the rows; a
  header that scaled or faded with the row under it would no longer cover it. A scroll lays
  the sliver out and rebuilds nothing. The transform is about the item's own box; the item's
  layout is untouched, so scroll extent and positions are the same with and without an
  effect.
- **Hit testing and semantics** go through the sliver transform seam
  ([design.md](design.md)): the item is hit and published through the transform it is painted
  with. This is why the item is gated by its dependency and edits no frozen crate itself.
- **Cost.** A transform is a canvas transform. An opacity below one costs a layer for that
  item, which the documentation says; an effect that returns no opacity costs none.
- **Not included.** A blur per item: a filter is a paint effect of the item's own subtree
  (W13). The carousel keeps its own geometry; moving it onto `ItemEffect` is not in this spec.
- **Widgets.** `.item_effect(..)` on `SliverList`, `SliverFixedExtentList`,
  `SliverVariedExtentList`, `SliverGrid` and the `ListView` and `GridView` builders.
- **Pitfalls elsewhere (recollection).** Hit testing against the untransformed rectangle;
  effects driven by a scroll listener that rebuilds every frame.
- **Alternative: a widget per item that reads the scroll position.** A rebuild or a repaint
  listener per item per frame, and a transform the list's hit test does not know. Rejected.

## W26. A blend group and a widget mask

- **What exists.** `flui-layer` has `OpacityLayer`, `ColorFilterLayer`, `ImageFilterLayer`,
  clips and transforms. Only `ShaderMaskLayer` and `BackdropFilterLayer` carry a blend mode; no
  layer composites an isolated group with one. `ShaderMask` masks by a shader, not by a widget.
- **One primitive.** A group layer *(proposed, `flui-layer`)*: its children are drawn into an
  isolated group, and the group is composited with a blend mode. A mask is two of them: the
  content in a source-over group, and inside it, after the content, the mask child in a
  destination-in group.
- **Shape.** The group's blend mode is a field of `PaintOpacity`, the shape
  `crates/flui-rendering/ARCHITECTURE.md` plans ("`blend` on `PaintOpacity`": an "additive
  field on the `#[non_exhaustive]` struct"), so a node's group is composited once with an
  alpha and a mode ([design-parity.md](design-parity.md), W13, "Order"). A node that asks
  for a mode other than source-over, or for isolation, gets a group even at full opacity.
  - `RenderBlendGroup` *(proposed, `proxy/blend_group.rs`)*: a proxy whose `paint_effects`
    returns the mode. Under an opacity on the same node the group fades and blends as one;
    an opacity in an ancestor composites the already-blended result.
  - `RenderMask` *(proposed, `proxy/mask.rs`)*: two children, content first. Its own effects
    ask for an isolated source-over group; inside it the mask child is painted after the
    content in a destination-in group. The mask child is laid out tight at the content's
    size. It is painted, in its group, and is neither hit nor published: the object's
    `hit_test` asks only the content and `visits_child_for_semantics` is false for the mask.
- **No layer when there is nothing to composite:** an empty or fully transparent group pushes
  none.
- **Gate.** `flui-layer` (the layer), `flui-engine` (lowering it to an offscreen group),
  `flui-rendering` (the field on `PaintOpacity`, and the records that state the composite:
  the "Deferred producers" row and the documentation of `PaintEffects`). It follows the
  subtree filters, which add the first new field.
- **Widgets.** `BlendGroup::new(mode, child)`, `Mask::new(content, mask)`.
- **Cost.** An offscreen group per use; unmeasured ([design.md](design.md), "Unverified"). The
  ADR measures it before the item is accepted.
- **Pitfalls elsewhere (recollection).** A blend mode outside an isolated group blends with
  whatever is behind it; clear and destination-in are silently wrong without an offscreen
  group; anti-aliasing seams at a mask's edge at fractional offsets (R26's row).
- **Alternative: `PaintContext::with_blend_group` scopes.** As for the filters: a scope is
  inside the object's paint, so a change of mode repaints the subtree.
- **Alternative: compose a mask from `ShaderMask` and a snapshot of the mask widget.** The
  snapshot is an image made in an earlier frame. Rejected.

## Deferred

Not built by this spec; each has the condition under which it returns.

| Candidate | Why not now | Returns when |
|-----------|-------------|--------------|
| Child-declared scroll snap | `SnapPolicy` is an open trait with three implementors, so a settle rule is already pluggable. A child-declared target for lazy items needs "the snap offset of item `i`" from the offset index | A third scrollable needs targets declared by its children |
| Typed `Layout` trait with a cache and per-child values | It replaces `CustomMultiChildLayout`, whose delegate lives in `flui-rendering` (frozen) and has two production users (`packages/flui-material/src/scaffold.rs`, `packages/flui-cupertino/src/navigation_toolbar.rs`). The rule it would enforce for hidden children is the shown answer's | The freeze lifts; the shown answer's record is the result type it returns |
| Masonry sliver | An item's lane depends on every earlier extent: a lane index beside the offset index, stable in both scroll directions | The varied-extent list and sticky rows have shown the walk's shape holds for a second index |
| Multi-slot build during layout | Generalises ADR-0017 from one slot to keyed slots: an ADR, a `flui-view` element, a bound on passes | A catalog widget needs "build as many as fit" and `LayoutBuilder` cannot give it |
| Flex shrink and basis; wrap with grow | Wanted by code ported from the web; nothing is blocked. `flex.rs` is 1,166 lines, so it is a module beside it | After the grid, which removes the commonest reason to want it |
| A sticky box in a plain scroll view | Needs the scroll offset at paint time or a relayout per scroll step for one box | A caller needs it outside a lazy list |
| Balanced text wrapping | A width search over paragraph layouts; `paragraph.rs` is about to change under W14 | W14 has landed |
| Inset host for an overlaid bar | A composition over W19 with a one-frame lag on first layout | The lag is seen; then a two-child layout, small |
| Split view | A catalog widget over flex and a drag handle | The desktop catalog needs it |
| Viewport-relative sizing | A value published at build is one layout behind; `LayoutBuilder` outside the scroll view answers it | — |

## Rejected

| Candidate | Reason |
|-----------|--------|
| Alignment guides, last baseline | A second alignment query on the render protocol, in `flui-rendering`. Not a change this spec may make for a feature no caller has asked for |
| Public pluggable lazy layout | It would publish the request strategy, the retain band and the pinned rule as API. `walk_virtualizer_band` is that seam, kept `pub(crate)`, and W8, W9 and W20 are its users |
| Lazy wrap | Runs of unknown width over lazy children need the item above. No caller |
| Overlapping slivers; animated paint extent | A background behind a list is `DecoratedSliver`; a pinned overlay is a header in a group; an animated extent is the tree's reveal, which is not exported as a wrapper until a second caller exists |
| Recycling by content type | Creating an element and a render object is cheap here, and recycling keeps state that belongs to another item. Measure first |
| Constraint-solver layout | Chains, barriers and bias are a specification of their own; a package over a layout trait |
| Lookahead and shared-element layout as a render primitive | Doubles layout; a slide between two observed rectangles (W19) and `RenderAnimatedTransform` reach most of it as a package |
| `content-visibility` | Lazy lists are FLUI's answer; remembered sizes make the scroll extent jump, and skipped content must still be published |
| User shaders on a subtree | A WGSL surface with the uniformity rule of AGENTS.md and a portability matrix, for a niche. After the paint-effect ADR settles |
| Subgrid, named areas, dense placement | W21, "Not included" |
| Multi-column text, floats, exclusions | Fragmentation across boxes; neither constraints-down layout nor the text shaper offers it |
| A container-query render object | `LayoutBuilder` is it |
