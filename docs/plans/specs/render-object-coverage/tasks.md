# render-object-coverage: tasks

- **Status:** In progress. Requirements and design approved by the owner on 2026-11-25, the decisions in design.md as recommended; the gated tasks follow the pipeline rule of AGENTS.md since 2026-12-14; the table below records each task
- **Date:** 2026-11-25
- **Base:** `main` @ `fcab477`
- **Design:** [design.md](design.md) (shared seams, ADR list, decisions),
  [design-parity.md](design-parity.md) (W1–W18), [design-beyond.md](design-beyond.md)
  (W19–W26); [requirements.md](requirements.md) (R1–R26, gates G1–G3).

## Execution rules

- **One task, one branch, one pull request, one writer per file set** (AGENTS.md, "Working
  here"). "Owns" below is the file set; a task that finds it needs a file another open task
  owns stops and says so here.
- **Shared one-line files.** A task that adds a render object or a widget adds one line to
  each of: `crates/flui-objects/src/lib.rs` and the family's `mod.rs`; the `RENDER_OBJECT_TYPES`
  list and, for a new family, the two mount lines, its name in `family_files![..]` and the
  `family_*` test in `crates/flui-objects/tests/render_object_harness.rs`; the `mod` line of
  `crates/flui-view/src/element/mod.rs` for a new lazy sliver's file;
  `crates/flui-widgets/src/lib.rs`, the family's `mod.rs` and
  `crates/flui-widgets/tests/main.rs`. An entry in "Mapping decisions" of
  `crates/flui-objects/ARCHITECTURE.md` is its own paragraph. These edits are not ownership;
  they are rebased mechanically.
- **`crates/flui-view/src/element/sliver_adaptor.rs` is owned, not shared.** It holds the lazy
  element's manager and, as full blocks, the `LazyMultiBoxRender` implementation and the
  configuration of each of the four lazy slivers. A new lazy sliver (RC8, RC9, RC27) puts its
  block in a file of its own beside it and does not edit it. The tasks that do edit it are
  RC38, RC39 and RC24, one at a time, RC38 and RC24 before RC39. RC43 moves the four
  lazy slivers' readers in `flui-objects` and does not touch it.
- **A record a task makes untrue is that task's to rewrite.** A task that changes what a
  sentence of an `ARCHITECTURE.md`, a module's documentation or an ADR states owns that
  sentence and names it under "Owns".
- **Checks of the crates touched, in the foreground, one at a time** (builds queue through
  heli): `cargo fmt --all`, then for each crate `cargo heli clippy -p <crate> --all-targets --
  -D warnings` and `cargo heli nextest run -p <crate>`. A task that changes a public API also
  runs its dependents. Whoever coordinates runs the workspace-wide checks once.
- **Every behaviour has a test that fails without it** ("Before each push", item 10): the
  task's rows are run with the change reverted, and the mutation run over its own lines goes
  to the review.
- **A consumer-visible change adds `changelog.d/<branch-slug>.md`.** A task that replaces a
  form names the old form and its migration there.
- **Gated tasks** (G1) are marked *gated* with the files of `flui-layer`, `flui-rendering`,
  `flui-painting` or `flui-engine` they need. Each pull request says which kind of pipeline
  change it is (AGENTS.md, "Build what is accepted before designing further"): it builds the
  ADR its task depends on once that ADR is accepted, or, like RC44, restructures inside the
  accepted decisions. A task that edits no pipeline crate and depends on a gated one is not
  gated; it waits on its dependency.
- **An ADR task is a design change:** it is read with the design lenses before it merges
  (AGENTS.md, "Before a merge"), and the code tasks it blocks do not start until it is
  accepted. It merges `Proposed`. The change that accepts it writes the `Supersedes:` and
  `Superseded-by:` pair, leaves the superseded record's text as it is, and adds one bullet per
  unbuilt section under "Accepted ADR sections not built yet" of
  [gaps.md](../../../gaps.md#accepted-adr-sections-not-built-yet); each code task removes the
  bullets it builds, and the last writes `Implemented` on the record.
- **An ADR for a pipeline crate comes before its code.** RC16, RC19, RC23, RC26 and RC29
  decide in `flui-layer`, `flui-rendering`, `flui-painting` or `flui-engine`; each code task
  they block starts once its ADR is accepted.
- **The record first.** A task that pins a tracker row marked `†` in
  [requirements.md](requirements.md) reads the thread before writing the test and corrects the
  row. A task of R19–R26 checks the pitfalls it relies on against the other framework's source
  or tracker and replaces "recollection" in its requirement with what it found.
- **The shared row.** A task whose object keeps an `OverflowClip` or a `SliverParts` adds
  its call of `harness_<object>_hits_and_publishes_a_child_only_where_it_paints`, with both
  builders; `every_keeper_of_a_shown_record_runs_the_shared_row` (RC1) fails the crate's
  tests until it does.
- **Runs owed on devices.** A task whose behaviour a host decides (a wheel's units, an IME, a
  pointer kind) adds the row to `crates/flui-native/platform-parity.toml`, restates
  `docs/platform-parity.md` from it, and names the platforms in its pull request. The tasks
  that owe one say so below.

## Status

| Task | Content | Req. | Crates | Depends on | Gated | Status |
|------|---------|------|--------|------------|:-----:|--------|
| RC0 | Harness reads family modules; the guard counts `pub` rows, whole names and mounted files; `docs/testing.md` drops the copied count | R1 | `flui-objects` (tests), docs | — | | done |
| RC1 | The `shown` module with `OverflowClip`, the shared row and its guard; seven overflow objects move onto it; the gap entry narrows to the toolbar and the pipeline's recovery defect gets one | R2 | `flui-objects`, `flui-widgets`, `flui-testing`, docs | RC0 | | done |
| RC43 | `SliverParts` and the sliver frame; the carousel, the list, the fixed-extent list and the grid move onto it; `PinnedChildren` announces its slots on the pass and keeps none | R2 | `flui-objects`, docs | RC1 | | done |
| RC2 | Sliver pass-through base; seven proxies move to it | R3, R4 | `flui-objects` | RC0 | | done |
| RC3 | `MaxPaintRect`, `RenderSliverClip<S>`, `SliverClipRect`, `SliverClipRRect` | R3 | `flui-objects`, `flui-widgets` | RC43, RC2 | | done |
| RC4 | `RenderDecoratedSliver`, `DecoratedSliver` | R4 | `flui-objects`, `flui-widgets` | RC3 | | done |
| RC5 | `BlockSemantics`, `SliverVisibility` | R9 | `flui-widgets`, `flui-material` docs | — | | done |
| RC6 | `RenderOverflowBar`, `OverflowBar` | R9 | `flui-objects`, `flui-widgets` | RC0 | | done |
| RC7 | `RenderImage` colour, blend mode and opacity | R10 | `flui-objects`, `flui-widgets` | RC0 | | done |
| RC8 | The walk takes its extent source; `RenderSliverVariedExtentList` with authored extents, `SliverVariedExtentList`, the `ListView` constructor | R5 | `flui-objects`, `flui-view`, `flui-widgets` | RC0, RC42, RC43 | | done |
| RC9 | `RenderTreeSliver` with the reveal map and roster snapshots, `TreeSliver` and its roster | R6 | `flui-objects`, `flui-view`, `flui-widgets` | RC8, RC43, RC42 | | done |
| RC10 | `RenderPinnedHeaderSliver`, `RenderSliverResizingHeader`, `HeaderFrame`, their widgets; group rows | R7 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC11 | `RenderSliverFloatingHeader`, `SliverFloatingHeader`; the floating state leaves `sliver_persistent_header.rs` | R7 | `flui-objects`, `flui-widgets` | RC10 | | done |
| RC12 | `RenderSliverLayoutBuilder` and its element, `RenderSliverFractionalPadding`, `PageView::pad_ends` | R8 | `flui-objects`, `flui-view`, `flui-widgets` | RC2 | | done |
| RC13 | "Mapping decisions" entries for what stays covered by a different design; the nested-scroll behaviours against ADR-0209 | R18 | docs, `flui-widgets` (tests) | none | | done |
| RC14 | ADR-0424: a tap is classified against the regions on the path of its down, by the binding; its acceptance supersedes ADR-0208 §2 rule 4 in part | R12 | `docs/adr`, `docs/gaps.md` | none | | done |
| RC15 | Tap regions, the pointer route: event, registry, the record of a contact, every end of a contact, hold, capability, liveness from the frame on screen (two read-only predicates of `flui-rendering`, decision 21), `RenderTapRegion`, `RenderTapRegionScope`, `TapRegion`, the popup route's two forms, the field's overlays, the `flui-sdk` re-exports | R12 | `flui-interaction`, `flui-rendering`, `flui-objects`, `flui-view`, `flui-runtime`, `flui-widgets`, `flui-sdk`, `flui-testing` | RC14, RC0 | exception, decision 21 (`pipeline/owner/hit_test.rs`, `pipeline/owner/placement.rs`) | done in part (§5 rest in gaps) |
| RC16 | ADR: a subtree's filter and its group blend are paint effects | R11, R26 | `docs/adr`, `docs/gaps.md` | none | with RC17 | done |
| RC17 | The filter effect and the records of the effect order, `RenderColorFiltered`, `RenderImageFiltered` and their widgets | R11 | `flui-rendering`, `flui-engine` (tests), `flui-objects`, `flui-widgets` | RC16, RC0 | yes | done |
| RC18 | `RenderImage` inversion and filter quality | R10 | `flui-painting`, `flui-engine`, `flui-objects`, `flui-widgets` | RC7, RC16 | yes | done |
| RC19 | ADR: a paragraph lays out the boxes its spans embed, and an editing value holds its placeholders | R13, R14 | `docs/adr`, `docs/gaps.md` | none | with RC20 | done; ADR-0452 accepted |
| RC20 | Span children are `InlineSpan`s; a measured placeholder is tied to its child by its ordinal and shapes as an inline box | R13 | `flui-painting` and moved call sites | RC19 | yes | done |
| RC21 | `RenderParagraph` inline children, the span builder, `Text::rich` and `RichText` | R13 | `flui-objects`, `flui-view`, `flui-widgets`, `flui-semantics`, `flui-rendering` | RC20, RC43 | yes | done |
| RC22 | `RenderEditable` inline children; the editing value holds its placeholders with their ids and contents and is edited by range in the controller and the input session; the field builds its spans and children from it; the obscured field | R14 | `flui-objects`, `flui-widgets` | RC21 | | in progress: the value (ADR-0452 §9, §10) is built |
| RC23 | ADR: lazy children are requested by a typed key | R16 | `docs/adr`, `docs/gaps.md` | none | with RC24 | done; ADR-0453 accepted |
| RC24 | The request strategy, its element, retain set and pinned set take a key type | R16 | `flui-rendering`, `flui-view`, `flui-objects`, `flui-widgets`, `flui-testing`, `flui-foundation` | RC23 | yes | done |
| RC25 | `RenderTwoAxisViewport`, the uniform-cell layout, `TwoAxisScrollView`, one contact on two owners | R16 | `flui-objects`, `flui-view`, `flui-widgets` | RC24, RC43, RC45 | | not started |
| RC26 | ADR: a sliver states a per-child paint transform, the list wheel is a sliver, and a notch is the snap policy's step | R15, R25 | `docs/adr`, `docs/gaps.md` | RC23 | with RC31 | written; ADR-0544 proposed, waits for the owner |
| RC27 | `WheelGeometry`, `RenderSliverWheel`; the record's transform, opacity and two-part rule | R15 | `flui-objects`, `flui-view` | RC31, RC43 | | not started |
| RC28 | `ListWheelScrollView`, `WheelSnap`, `SnapPolicy::step` and the packet table in the scrollable, the looping wheel | R15 | `flui-widgets`, `flui-native` (the parity rows) | RC27 | | not started |
| RC29 | ADR: a native view is a scene node the host places | R17 | `docs/adr`, `docs/gaps.md` | owner decision | with RC30 | not started |
| RC30 | Native views, broken into tasks when RC29 is accepted | R17 | set by RC29 | RC29 | yes | not started |
| RC31 | The sliver per-child transform seam: the hook, the hit-test transform, a twice-painted child walked once | R15, R25 | `flui-rendering` | RC26 | yes | not started |
| RC32 | Tap regions, accessibility activations: one production door, a class for every action, classification by ancestry, regions told and no action stopped, the hand resolve-and-invoke form removed from the tests | R12 | `flui-protocol`, `flui-semantics`, `flui-interaction`, `flui-runtime`, `flui-testing`, `flui-widgets` (tests) | RC15 | | done |
| RC33 | `PopupPlacement`; the popup menu and the selection toolbar move onto it | R23 | `flui-widgets` | none | | done |
| RC34 | `RenderFirstThatFits`, `FirstThatFits` | R24 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC35 | The leading-run rule; `RenderWrap` with `max_runs`, an indicator and a keyed reserve; a stateful `Wrap` that relabels it on the split's wake | R22 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC36 | The `tracks` module; `TableColumnWidth` becomes `TrackSize` in every crate and package; `RenderTable` moves onto it | R21 | `flui-objects`, `flui-widgets`, `flui-sdk`, `flui-material` | none | | done |
| RC37 | `GeometryObserver`, a leader watch around its child | R19 | `flui-widgets` | none | | done |
| RC44 | `LeaderGeometry` reports the leader chain's transform and clip; `VisibilityObserver` with thresholds and a margin | R19 | `flui-rendering`, `flui-layer`, `flui-widgets` | RC37 | yes | done |
| RC38 | Sticky rows in `RenderSliverList` and `RenderSliverVariedExtentList`; the lazy element's one set kept outside the band | R20 | `flui-objects`, `flui-view`, `flui-widgets` | RC8, RC43 | | done |
| RC39 | `ItemEffect` on the four lazy slivers | R25 | `flui-objects`, `flui-view`, `flui-widgets` | RC31, RC38 | | not started |
| RC40 | The group layer, the blend mode on `PaintOpacity`, `RenderBlendGroup`, `RenderMask`, `BlendGroup`, `Mask` | R26 | `flui-layer`, `flui-engine`, `flui-rendering`, `flui-objects`, `flui-widgets` | RC16, RC17 | yes | done; the runs on hardware GPUs are a row of `platform-parity.toml` |
| RC41 | `RenderGrid`, `GridParentData`, `Grid`, `GridCell` | R21 | `flui-objects`, `flui-widgets` | RC36, RC1, RC0 | | done |
| RC42 | `Virtualizer::splice`, which returns the anchor it moved with its correction, and `extent_of`; the module documentation states what the code does | R5, R6 | `flui-rendering` | none | defect fix | done |
| RC45 | ADR: the two-axis viewport | R16 | `docs/adr`, `docs/gaps.md` | RC23 | with RC25 | not started |

"Defect fix" in the Gated column: the task edits a pipeline crate as a
defect fix (AGENTS.md, "Build what is accepted before designing further"); the owner confirms
that reading for RC42 in [design.md](design.md), "Decisions for the owner", 12 and 13. RC3
edits `flui-engine` on the same ground only if its readback row shows a seam. "With RCn": an
ADR for a pipeline crate, accepted before that code task starts ("Execution rules").

## Order and parallelism

1. **Gated:** each ADR first and its code
   after it is accepted: RC16, then RC17, then RC18 and RC40; RC19, then RC20, then RC21 and
   RC22; RC23, then RC24 and RC45, then RC25; RC26 after RC23, then RC31, then RC27 and RC28, and RC39
   after RC31 and RC38; RC44 after RC37; RC15 after RC14 (its exception, decision 21, is written),
   then RC32, which is not gated. RC15, RC17, RC21, RC24, RC31, RC40 and RC44 each edit
   `flui-rendering`, and no two of them run at once unless their files in it differ (RC17 and
   RC40 share `traits/paint_effects.rs` and the same paragraphs of its `ARCHITECTURE.md`;
   RC21 and RC24 are the files their sections list and share `pipeline/owner/semantics.rs`;
   RC31 is `traits/render_sliver.rs`, the sliver hit-test
   context and two walks; RC44 is `pipeline/owner/leader_watch.rs` and one paragraph of the
   `ARCHITECTURE.md`; RC15 is `pipeline/owner/hit_test.rs` and `placement.rs`). RC42 is
   `virtualization/` alone and meets none of them. RC20 and RC18
   are `flui-painting` with different files; RC40 and RC44 are `flui-layer` with different
   files.
2. **RC24 before RC39:** nothing but ADR-0453 holds RC24 back, and RC39 waits for RC31. The
   two meet in `sliver_adaptor.rs`, `band_parts.rs`, `sliver_list.rs`,
   `sliver_varied_extent_list.rs`, `sliver_fixed_extent_list.rs` and `sliver_grid.rs`, and
   each of these has one writer at a time.
3. **RC29 waits for the owner.**

Files edited by tasks that do not depend on each other are rebased, not owned twice:
`crates/flui-widgets/src/navigator/page_route.rs` (the popup's group in
RC15), `crates/flui-widgets/src/popup_menu.rs` (the placement in RC33, passing the opener's
group in RC15) and `crates/flui-widgets/src/text/selection_menu/toolbar.rs` (the placement in RC33,
joining the field's group in RC15). Whoever lands second rebases.

## Tier A, gated or waiting on a gated task

### RC15. Tap regions, the pointer route (gated, with the owner's exception)

- **What:** W12 as RC14 decides it, without the accessibility route (ADR-0424 §1 to §5).
  - The event and the registry: `TapRegionEvent` with its `TapContactId` and latched
    buttons, `TapPhase`, `TapOrigin`, `TapSide`, `TapRegionRegistry`, its ids and
    `mint_group`, and `TapRegionCell`, the trait a region's cell answers: an entry is an
    identity and a `Weak` to that cell, and the group, the consume flag and the callbacks are
    read from the cell. Members are told newest registration first. The `GestureBinding`
    creates the registry, and the presentation's assembly passes it to the `BuildOwner`
    through the constructor that takes the focus manager, in both constructors of
    `PresentationState`; the infallible `tap_regions()` capability.
  - The answer of a down's hit test: `DownHit`, the return type of the closure of
    `dispatch_pointer_on`, with `Unanswered`, the mark of a path a hit-test panic cut and,
    for an embedded surface, the marked render ancestors of its root; every caller of
    `dispatch_pointer_on` follows.
  - The record: `TapContact`, built from that answer and shared by `Rc` from
    `CachedPointerRoute`, listing the live members with their sides, with the slop latch.
    Liveness asked per member then, through the cell's `is_live`, for the `RenderId` its
    `RenderTapRegion` published into a `SubtreeAnchor`.
  - The order of a down's arm (ADR-0424 §3): `admit`, the hold, the route's dispatch, the
    hold latch, the regions' `Down`, and no close of the arena for a contact that ended in
    between; a `Cancel` caused by a `Down` callback is told after that callback returns.
  - The ends: `PointerSequences`'s three removers are `#[must_use]` and answer a `Removed`,
    reached through `Removed::end`; one row per row of ADR-0424 §3's table, the route
    replaced at admission and the end during a down's delivery among them. A close tells
    regions in one step of `retire_closed`, after the arena's drain and in its mode, and a
    terminal in flight when a close is asked for is told there. The rustdoc of
    `cancel_all_pointer_sequences`, `cancel_active_pointers` and `handle_lifecycle_pause` is
    rewritten: the pause path is silent for a route's targets, and arena members and regions
    hear the cancel.
  - The hold: the arena's answer, to its own crate, to whether a member other than a given
    one holds a contact on its down, and the hold latch the binding sets from it before the
    arena closes; the hold the binding admits for a consuming region and its row in the
    ownership table. The consume flag is off unless a view sets it. The paragraph "A hold is
    an admission kind" of `crates/flui-interaction/docs/ARCHITECTURE.md` is rewritten for
    its three producers (the moving scrollable, the double tap's bounced down, the binding
    for a consuming region).
  - The objects and views: `RenderTapRegion`, `RenderTapRegionScope`; `TapRegion`,
    `TapRegionScope`, `TapRegionGroup::maybe_of`, an inherited value.
  - The popup route's two forms: one field holds the route's pointer dismissal. A modal
    route wraps its barrier and page in a `TapRegionScope`;
    `PopupRoute::dismiss_outside(OutsideDismissal)` gives the route no barrier and a page in
    a `TapRegion` that calls `maybe_pop` on an outside `Tap`. `PageHandle::push_popup` keeps
    its signature. Escape pops a route that either form can dismiss (`RouteKeys`), and the
    outside form publishes its dismiss node from a box under the page that takes no hit.
  - `ContextMenuArea` (`popup_menu.rs`) moves to the second form with the group its state
    reads or mints, and its opener is a region of that group. It consumes on every
    platform, as its barrier did. **An ancestor scroll closes the menu:** the area subscribes
    to the position of the nearest scrollable above it (`ScrollPositionScope`) and closes its
    menu when it changes, since the menu's anchor is a rectangle fixed at open
    (`a_context_menu_closes_when_an_ancestor_scrolls`). Its tests of the barrier move to the
    region, each change of expectation justified in the pull request.
  - The field's group, minted by its state, and its handles and toolbar reading it from
    that state; the names re-exported from `flui_sdk::interaction`.
  - The task removes its bullets from `docs/gaps.md`, "No tap regions" among them.
- **Frozen-crate files:** `crates/flui-rendering/src/pipeline/owner/hit_test.rs`
  (`is_shown_box` becomes the public `PipelineOwner::shows`) and
  `crates/flui-rendering/src/pipeline/owner/placement.rs` (`PipelineOwner::painted_before`,
  a new read of `last_child_paint_orders`). Both read the records of the last frame and
  change no behaviour. The owner granted these two files an exception on 2026-12-09 (decision
  21 of [design.md](design.md)): the task may start while ADR-0304 or ADR-0305 has a bullet.
  The exception covers the two predicates and no other edit of a frozen crate.
- **Owns:** a new module `crates/flui-interaction/src/pointer/tap_region.rs`, the collection,
  the hold and the removers' callers in `crates/flui-interaction/src/binding/mod.rs`, the
  removers in `binding/pointer_sequences.rs`, the hold question in
  `crates/flui-interaction/src/gesture/arena/`, that paragraph of
  `crates/flui-interaction/docs/ARCHITECTURE.md`; the two frozen-crate files above; the
  registry's field in `crates/flui-view/src/owner/build_owner.rs` and `binding.rs`, the
  capability in `crates/flui-view/src/context/build_context.rs` and its implementations; the
  wiring in `crates/flui-runtime/src/presentation/assembly.rs` and the hit closures of
  `crates/flui-runtime/src/ui_runtime/input.rs`, `frame.rs` and `agent.rs`;
  `crates/flui-objects/src/interaction/tap_region.rs` (new),
  `crates/flui-objects/tests/harness/tap_region.rs` (new);
  `crates/flui-widgets/src/interaction/tap_region.rs` (new) and its test module; the two
  forms in `crates/flui-widgets/src/navigator/modal_route.rs`, `page_route.rs` and
  `route_keys.rs`, and `popup_menu.rs` with `tests/context_menu_area.rs`; the group of the
  overlay entries in `crates/flui-widgets/src/text/editable_text/handles.rs`,
  `text/selection_area/handles.rs` and `text/selection_menu/toolbar.rs`; the re-export lines
  of `crates/flui-sdk/src/lib.rs` and its surface test; the new row in
  `crates/flui-testing/src/ownership.rs`; the perf scenarios in `flui-widgets`; the sentence of ADR-0330 §2 named under RC14. The records
  the task makes untrue, each rewritten in it: the section "`ContextMenuArea` shows its menu
  as a popup route" of `crates/flui-widgets/ARCHITECTURE.md` (a barrier-dismissible route, a
  tap outside that hits the barrier, the dismiss node as the barrier's); the section "Tap
  regions have no surface object" of `crates/flui-objects/ARCHITECTURE.md` ("FLUI has no tap
  regions yet", "no test holds this").
- **Tests:** R12's tests, as named there, except those RC32 names; the harness rows
  `harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below` and
  `harness_tap_region_scope_marks_its_hit_entry`; the ownership table's new row;
  `a_move_allocates_nothing_for_the_regions_of_its_contact`; the perf scenarios of a down
  and an up with no region, with one and with a thousand, run on the branch with
  `gh workflow run Perf --ref <branch>`.
- **Checks:** clippy and nextest for `flui-interaction`, `flui-rendering`, `flui-objects`,
  `flui-view`, `flui-runtime`, `flui-widgets`, `flui-sdk`, `flui-testing`, and for
  `flui-material`, whose dialogs are modal routes.
- **Owed on devices:** an outside tap from touch, mouse and stylus on each host, and a first
  click on an inactive window on macOS, as rows of `platform-parity.toml`.
- **Depends:** RC14, RC0 **Size:** L

### RC16. ADR: filters and group blend as paint effects

- **What:** the ADR of W13 and W26: field or scope; the order, recommended as the group
  composite (alpha and blend mode as one step, on `PaintOpacity`), the clip, the filter, the
  transform; a filter as a function of the size; bounds and rounding; the group layer for
  blend and mask, with its measured cost; what a filter over a native view does until W17
  decides. Its first step checks the prior art the order cites. Written when RC17 may start.
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC17, RC18 and RC40 remove. **Depends:** — **Size:** M

### RC19. ADR: inline boxes

- **What:** the ADR of W14: the span tree, the ordinal that ties a measured placeholder to
  its child in a paragraph, the placeholder's two size forms, where measurement sits,
  intrinsics and dry layout, no implicit scaling, the semantics order and label, and the
  editing value: one type that holds the text and a list of placeholder positions, each with
  an id from the module's process mint and the content the application gave it, changed only
  by a range replace (narrowed to what it changes, widened where that is open, then counted)
  and `insert_placeholder(at, content)`, held by the controller and by the input session's
  document; the field building its spans and children from it; the obscured field. It is
  [ADR-0452](../../../adr/ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md).
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC20, RC21 and RC22 remove. **Depends:** — **Size:** M

### RC20. Span children and inline-box shaping — gated

- **What:** W14 in `flui-painting`: `TextSpan.children` becomes `Vec<InlineSpan>`; the two
  size forms of `PlaceholderSpan`, `Measured` without a payload, and `PlaceholderOrdinal`; a
  placeholder is an inline box to Parley and one position in the text; `TextPainter` takes a
  slice of `PlaceholderDimensions` in ordinal order and returns one `Option` of a rectangle
  per measured placeholder in the same order, and answers a missing dimension with a typed
  error. `PlaceholderDimensions` gets its consumer and its line in `typography/README.md`
  is corrected. `PlaceholderSpan` keeps `PartialEq` and its `serde` derive; its serialized form
  and that of a `TextSpan` with children change. Every user of the
  old child type and of `PlaceholderSpan`'s fields in the workspace moves in this change.
- **Frozen-crate files:** `crates/flui-painting/src/typography/text_spans.rs`,
  `typography/README.md`, `text_painter/measure.rs` and the painter's layout entry,
  `parley_text/shape.rs`.
- **Owns:** those, and each call site the compiler names (expected in `flui-objects/src/text/`
  and `flui-widgets/src/text/`).
- **Tests:** in `crates/flui-painting/tests/`: `a_placeholder_takes_one_text_position`,
  `a_nested_placeholder_reserves_its_box_on_the_line`,
  `a_hidden_placeholder_has_no_rect_and_the_others_keep_theirs`,
  `a_measured_placeholder_after_a_fixed_one_is_found_at_its_own_ordinal`,
  `a_baseline_placeholder_sits_on_the_baseline`,
  `placeholders_in_right_to_left_text_are_ordered_with_their_runs`,
  `a_justified_line_moves_its_placeholders`,
  `a_painter_without_a_placeholders_dimensions_returns_an_error`,
  `a_span_tree_rebuilt_with_the_same_shape_names_the_same_ordinals`,
  `text_without_placeholders_shapes_as_before` (existing snapshots unchanged; a changed
  snapshot is justified in the pull request or is the defect).
- **Checks:** clippy and nextest for `flui-painting` and every crate with a moved call site;
  `cargo heli test --doc -p flui-painting`.
- **Depends:** RC19 **Size:** L

### RC21. Paragraph inline children (gated)

- **What:** ADR-0452 §5 to §8 in `flui-objects` and `flui-widgets`: `RenderParagraph` with
  `Arity = Variable` in the form the text family then has (a dropped `Laid` of ADR-0521, or
  `shown::InlineParts`), `SemanticsRegions::among_children` and its walk, the span builder,
  the multi-child element for `RichText`, the `children` hook for `Text`, `Text::rich`, a
  text nested in a paragraph under a `SelectionArea`.
- **Frozen-crate files:** `crates/flui-semantics/src/regions.rs`, `tree.rs`;
  `crates/flui-rendering/src/pipeline/owner/semantics.rs` and `semantics/regions.rs` (the walk),
  `context/intrinsics.rs`, `pipeline/owner/query.rs` and `subtree_arena.rs` (a child measured dry
  inside an intrinsic computation).
- **Owns:** those, `crates/flui-objects/src/shown.rs` (the new record, in the form of `main`),
  `text/paragraph.rs`, `crates/flui-objects/tests/harness/inline_children.rs` (new),
  `crates/flui-widgets/src/text/` (the span builder, `rich_text.rs`, `text.rs`,
  `selection_area/`), the hook in `flui-view`, and in `flui-painting` what a placeholder speaks
  (`typography/text_spans.rs`).
- **Tests:** R13's eleven harness rows and six widget tests, as named there.
- **Checks:** clippy and nextest for `flui-objects`, `flui-widgets`, `flui-view`,
  `flui-semantics`, `flui-rendering`.
- **Depends:** RC20, RC43 **Size:** L

### RC22. Editable inline children

- **What:** ADR-0452 §5 for `RenderEditable`, the field's part of §6, and §9 to §11: the
  caret, selection and deletion rules of R14. The editing value becomes `EditingText`: the
  text with its placeholder positions, ids and contents, changed by `replace(range, &str)`
  and `insert_placeholder(at, content)`. Every holder of the value holds it through the one
  shared handle, the writes of a lock that touch are one `replace`, and the history's steps
  hold the placeholders of their stretches. The field builds its spans from the value, each
  placeholder's content builds its child, keyed by the id, and the field takes no builder. An
  obscured field masks a placeholder and builds no content.
- **Owns:** `crates/flui-objects/src/text/editable.rs` and `text/editable/`, its harness rows;
  `crates/flui-widgets/src/text/editing_text.rs` (new), `controller.rs`
  (the stored value and its write methods), `edit_history.rs`, `text_store.rs` (the
  document's text and the write-back),
  `crates/flui-widgets/src/text/editable_text/field_view.rs`, `clipboard.rs` and
  `obscuring.rs`.
- **Tests:** R14's harness rows and widget tests, as named there; the existing
  text-store and controller suites unchanged.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets` (the editable-text
  suites).
- **Owed on devices:** composing and deleting beside a placeholder through each host's IME,
  as a row of `platform-parity.toml`.
- **Depends:** RC21 **Size:** M

### RC23. ADR: typed lazy key

- **What:** the ADR of W16: the request strategy, retain set and pinned set generic over a
  key; one owner of the key-to-child mapping, with the swap and the keep-alive removal; the
  three options. Written when RC24 may start.
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC24 and RC25 remove. **Depends:** — **Size:** M

### RC24. The request strategy takes a key type — gated

- **What:** W16's contract, as
  [ADR-0453](../../../adr/ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §1 to §6
  decides it: the typed key, the demand, the host's map, `LazySlot`, the reconcile and the
  leases. The lazy slivers keep `usize` and their behaviour; the change is proven by every
  row of their harness and every lazy-list widget suite passing, with the expectations the
  record's "Confirmation" lists as moved and no other.
- **Frozen-crate files** (`flui-rendering`): `lazy.rs` (new), `context/layout.rs`,
  `protocol/erased_layout.rs`, `protocol/sliver_protocol.rs`, `protocol/box_protocol.rs`,
  `storage/entry.rs`, `pipeline/owner.rs`, `pipeline/owner/layout.rs`, `subtree_arena.rs`,
  `construction.rs` and the removal of a node, `semantics.rs` and `semantics/kept.rs`,
  `lazy/slot.rs` (new), `parent_data/sliver_variants.rs`, the parent data of a
  cell, and two paragraphs of `ARCHITECTURE.md`.
- **Owns:** those, and the file set "What each change builds" of the record lists for the
  first change: in `flui-view`, `element/lazy_children.rs` (new, in place of
  `sparse_children.rs`), `element/lazy_render.rs` (new), `sliver_adaptor.rs`, the lazy
  slivers' files beside them and the rest it names; the lazy files of `flui-objects`; the
  documentation lines of `flui-foundation`'s `observe.rs`; `flui-testing`'s
  `widgets/harness.rs`; `flui-widgets`' `scroll/sliver_list.rs`. The one index a list keeps
  outside its band is part of its region, and the held children stay resolved from their
  leases.
- **Tests:** the rows of `family_sliver_lists` and the lazy-list widget suites; in
  `flui-view`, which owns the map, `a_keyed_request_builds_the_child_for_its_key`,
  `a_retain_set_drops_only_the_children_outside_it`,
  `two_keyed_children_moved_onto_each_other_are_swapped` and the rest of the record's table
  for that crate; in `flui-rendering`, the record's table of the demand.
- **Checks:** clippy and nextest for `flui-rendering`, `flui-view`, `flui-objects`,
  `flui-widgets`, `flui-testing`, `flui-foundation`.
- **Depends:** RC23; before RC39 (`sliver_adaptor.rs`) **Size:** L

### RC45. ADR: the two-axis viewport

- **What:** the record ADR-0453 leaves to its second change: what a table lays out for a cell
  with no child, what it publishes from a cell's key, the form of the viewport, and the kind of
  a box that builds children on demand, which the record adds to ADR-0521 (ADR-0453 §3, §4,
  §10). Written when RC25 may start.
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC25 removes. **Depends:** RC23 **Size:** M

### RC25. Two-axis viewport

- **What:** W16: `TwoAxisLayout`, `RenderTwoAxisViewport<L>` keyed by `CellIndex`, in the
  form RC45 decides, the uniform-cell layout with pinned rows and columns,
  `TwoAxisScrollView` with `DiagonalDrag`. The first step of the widget is the entry in
  `scroll_owner.rs` that begins, updates and ends one contact on two owners under one
  `FirstPanic`, with its two tests. The change measures the scan of `resident_slot`
  (ADR-0453, "What each change builds").
- **Owns:** `crates/flui-objects/src/sliver/viewport/two_axis.rs` (new),
  `crates/flui-objects/tests/harness/two_axis_viewport.rs` (new), a keyed element in
  `flui-view`, `crates/flui-view/tests/two_axis_host.rs` (new),
  `crates/flui-widgets/src/scroll/two_axis_scroll_view.rs` (new) and its test module; the
  two-owner entry in `crates/flui-widgets/src/scroll/scroll_owner.rs`; in
  `crates/flui-widgets/tests/perf.rs`, the scenarios `two_axis_scroll_to_end_small`,
  `two_axis_scroll_to_end_large` and `two_axis_window_fill` with their baseline files.
- **Tests:** R16's harness rows, host tests and widget tests, as named there.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view`, `flui-widgets`.
- **Depends:** RC24, RC43, RC45 **Size:** L

### RC26. ADR: a sliver's per-child transform, and the wheel

- **What:** written:
  [ADR-0544](../../../adr/ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md),
  Proposed, waiting for the owner. It places a child under a transform in layout instead of adding a
  hook (§1), makes the wheel one sliver whose magnified item is drawn once (§2), loops it over a run of
  2^31 slots, since the reverse group's arithmetic does not close (§3), and gives `SnapPolicy` the step
  of a notch with the table of packets per host (§4). Item effects need nothing beyond it (§5).
- **Left to the owner:** the decision itself and the record's "Questions for the owner": the magnifier drawn
  once against R15's item "drawn in both parts"; an item without a trapezoid; the two provided methods of
  `SnapPolicy`; a wheel's position told in items, a looping one's without a scroll range.
- **On acceptance:** its bullets in `docs/gaps.md`, which RC31, RC27, RC28 and RC39 remove, and the
  rewrites of this spec that its "What acceptance writes" lists. Until then RC31, RC27 and RC28 below
  describe the design of [design.md](design.md).
- **Depends:** RC23 **Size:** M

### RC31. The sliver per-child transform seam — gated

- **What:** [design.md](design.md), "A sliver states a per-child paint transform":
  `RenderSliver::apply_paint_transform` and its blanket forwarding; the sliver hit-test
  context's transform reaching the driver; the input-region and presented-node walks visiting
  a twice-painted child once.
- **Frozen-crate files:** `crates/flui-rendering/src/traits/render_sliver.rs` and the blanket
  forwarding to `RenderObject`; `context/hit_test.rs` (the box's transform
  scopes); `pipeline/owner/input_regions.rs`, `presented.rs`.
- **Owns:** those and their tests in `flui-rendering`.
- **Tests:** `a_sliver_without_the_hook_maps_its_children_as_before`,
  `a_hit_under_a_transformed_sliver_child_carries_its_transform`,
  `a_child_painted_twice_reports_its_regions_once`; every sliver row of the harness unchanged.
- **Checks:** clippy and nextest for `flui-rendering`, `flui-objects`, `flui-widgets`.
- **Depends:** RC26. The third part is a defect fix and may land alone before RC26.
  **Size:** M

### RC27. The wheel sliver

- **What:** W15: `WheelGeometry` and its parameter newtypes, `RenderSliverWheel` on
  `SliverParts` and the seam; its `LazyMultiBoxRender` block and configuration in a new
  file of `flui-view`. The record gains what the wheel is the first to use: a part's
  transform and opacity, `transform_of`, and the two-part rule.
- **Owns:** `crates/flui-objects/src/sliver/wheel/` (new), `crates/flui-objects/src/shown.rs`
  (after RC43), `crates/flui-objects/tests/harness/wheel.rs` (new),
  `crates/flui-view/src/element/sliver_wheel.rs` (new).
- **Tests:** R15's nine harness rows, as named there, and the shared row.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view`.
- **Depends:** RC31, RC43 **Size:** L

### RC28. The wheel widget

- **What:** `ListWheelScrollView`, its controller, `WheelSnap`, the looping wheel in the form
  RC26 decides, and the notch of [design.md](design.md), "One settle rule for a scrollable,
  and a notch that moves one item": the provided `SnapPolicy::step`, the split of
  `wheel_axis_delta` so the axis is chosen once, the packet-to-items function with the
  fraction carried on `WheelMotion`, and `WheelSnap`'s implementation. The record "Wheel
  precision selects local animation policy" of `crates/flui-widgets/ARCHITECTURE.md` is
  rewritten to the whole rule.
- **Owns:** `crates/flui-widgets/src/scroll/list_wheel/` (new) and its test module; the
  method in `crates/flui-widgets/src/scroll/nested/snap.rs`; `WheelMotion`, `wheel_claim`
  and `wheel_axis_delta` in `crates/flui-widgets/src/scroll/scrollable.rs`; that record of
  the `ARCHITECTURE.md`.
- **Tests:** R15's widget tests, as named there; the record's four tests
  (`notched_wheel_accumulates_distance_and_eases_out_in_150ms`,
  `precise_and_unknown_wheels_interrupt_synthetic_motion_once`,
  `replacing_or_unmounting_a_scrollable_retires_its_notched_motion`,
  `dragging_interrupts_notched_motion_and_windows_progress_independently`) unchanged.
- **Checks:** clippy and nextest for `flui-widgets`.
- **Owed on devices:** the packet each host sends for a mouse wheel, a high-resolution
  wheel and a touchpad, and that a browser's wheel scrolls a picker and settles, as rows of
  `platform-parity.toml`.
- **Depends:** RC27 **Size:** M

### RC29. ADR: native views

- **What:** the ADR of W17, after the owner decides that native views enter the contract and
  for which hosts. It answers each row of R17's table and R17's two rules: a view without a
  placement in a frame is hidden with that frame, and a host that cannot embed a view
  answers with a typed refusal, the headless host included. Written when the owner has
  decided and RC30's first task may start.
- **Owns:** one new file in `docs/adr/`; the gap entry "No native views inside the UI" is
  rewritten to point at it, with a bullet per unbuilt section on acceptance.
  **Depends:** owner decision **Size:** L

### RC30. Native views — gated

- **What:** not broken down. When RC29 is accepted this row is replaced by its tasks, the
  texture-backed path first; runs owed on devices become rows of
  `crates/flui-native/platform-parity.toml`.
- **Depends:** RC29

## Tier B, beyond Flutter

### RC39. Item effects

- **What:** W25. `ItemEffect`, `ItemProgress`, `ItemAppearance`, `sliver/item_effect.rs`; the
  effect as the last step of `band_parts.rs`, not applied to a stuck header; the optional
  effect on the four lazy slivers and `.item_effect(..)` on their widgets.
- **Owns:** `crates/flui-objects/src/sliver/item_effect.rs` (new), `band_parts.rs` (after
  RC38), `sliver_list.rs`, `sliver_varied_extent_list.rs`, `sliver_fixed_extent_list.rs`,
  `sliver_grid.rs`; `crates/flui-objects/tests/harness/item_effect.rs` (new); the
  configurations in `crates/flui-view/src/element/sliver_adaptor.rs` and
  `sliver_varied_extent_list.rs`; the builder methods in `crates/flui-widgets/src/scroll/`.
- **Tests:** `harness_item_effect_scales_an_item_at_the_viewport_edge`,
  `harness_item_effect_is_hit_through_its_transform`,
  `harness_item_effect_leaves_the_scroll_extent_unchanged`,
  `harness_item_effect_with_a_non_finite_transform_hides_the_item`,
  `harness_item_effect_leaves_a_stuck_header_in_place_over_its_rows`,
  `harness_the_fixed_extent_list_and_the_grid_without_an_effect_paint_and_hit_as_before`,
  `harness_a_sliver_without_an_effect_maps_its_children_as_before`; widget test
  `scrolling_a_list_with_an_item_effect_rebuilds_nothing`.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view` and `flui-widgets`.
- **Depends:** RC31, RC38; not at the same time as RC24 **Size:** M

## Validation evidence

Each task records here the final names of its tests, the commands it ran with their results, and
the pull request. The sections and evidence of the tasks marked done in "Status" are in this file
at [`ac1a617`](https://github.com/vanyastaff/flui/blob/ac1a6179b47a8918d42bff25382ba56f129c9532/docs/plans/specs/render-object-coverage/tasks.md),
but for RC17 and RC40, whose tests ADR-0447 names under "Confirmation".

### RC15

Built, by ADR-0424 section:

- §1 and §2: `TapRegionEvent`, `TapContactId`, `TapPhase`, `TapOrigin`, `TapSide`,
  `TapRegionGroup`, `TapRegionId`, `TapRegionRegistry` with `mint_group`, `TapRegionCell` and
  `TapRegionRegistration` in `crates/flui-interaction/src/pointer/tap_region.rs`. The
  `GestureBinding` creates the registry; both constructors of `PresentationState`
  (`crates/flui-runtime/src/presentation/assembly.rs`) hand it to the `BuildOwner` through
  `WidgetsBinding::with_focus_manager`, and `LifecycleContext::tap_regions` reaches it.
- §3: `DownHit` is the answer of the hit closure of `dispatch_pointer_on` (`Unanswered`, a
  path cut by a hit-test panic, and an embedded surface's marked render ancestors, read by
  `enclosing_marks` in `renderer_binding.rs` and `embedded_surfaces.rs`); `TapContact`
  (`binding/tap_contact.rs`) is built from it and shared from `CachedPointerRoute`; the arm of a
  down (`binding/down_arm.rs`) runs admit, the hold, the route's dispatch, the hold latch and the
  regions' `Down`; `PointerSequences`'s removers answer a `#[must_use]` `Removed` reached through
  `Removed::end`, and a close tells regions in one step of `retire_closed`, after the arena's
  drain and in its mode. Liveness asks each member's `is_live`, which reads
  `PipelineOwner::shows` and `PipelineOwner::painted_before`, the two predicates decision 21
  grants; nothing else in `flui-rendering` changed. The rustdoc of
  `cancel_all_pointer_sequences`, `cancel_active_pointers` and `handle_lifecycle_pause` is
  rewritten.
- §4: the arena answers, to its crate, whether another member holds a contact on its down; the
  binding latches it before the arena closes and admits its own hold for a live consuming
  region. "A hold is an admission kind" of `crates/flui-interaction/docs/ARCHITECTURE.md` names
  the three producers, and a new section "Tap regions" there states the mechanism. The
  ownership table has the row "widget: consuming region / outside contact"
  (`crates/flui-testing/src/ownership.rs`).
- §5, in part: `RenderTapRegion` and `RenderTapRegionScope`
  (`crates/flui-objects/src/interaction/tap_region.rs`) with their harness rows; `TapRegion`,
  `TapRegionScope` and `TapRegionState` (`crates/flui-widgets/src/interaction/tap_region.rs`);
  a modal popup route wraps its barrier and page in a `TapRegionScope`
  (`navigator/modal_route.rs`). The names of the event are re-exported from
  `flui::interaction` and `flui_sdk::interaction`; the gallery has a `TapRegion` page and
  `TapRegionState` is under `support` in `examples/gallery/coverage.toml`.
- The section "Tap regions have no surface object" of `crates/flui-objects/ARCHITECTURE.md` is
  rewritten. The `docs/gaps.md` bullets of §1 to §4 and the ownership row are removed, and the
  entry "No tap regions" with them; the §5 bullet now names what is left, and the §6 and §7
  bullets stay for RC32.

Deviations:

- **The route dismissed outside is not built** (`PopupRoute::dismiss_outside`,
  `OutsideDismissal`, Escape for that form in `route_keys.rs`, its dismiss node), and with it
  `ContextMenuArea`'s move, its close on an ancestor scroll and ADR-0330 §2's sentence, which
  the block rewrites in the change that builds the second form. The ADR holds no design for
  the region's box: §2 puts a region on the path wherever a press lands in its box, and a
  route's page is placed by a layout the size of its overlay (an anchored route's, as
  `ContextMenuArea`'s, outside its page) or fills the overlay itself, so which box takes the region
  decides what an outside tap is. Recorded in the §5 bullet of `docs/gaps.md`. The section
  "`ContextMenuArea` shows its menu as a popup route" of `crates/flui-widgets/ARCHITECTURE.md`
  stays true and is unchanged.
- **The field's group is not built**: the field mints no group, drops no focus on an outside
  tap, and its handles and toolbar (`editable_text/handles.rs`, `selection_area/handles.rs`,
  `selection_menu/toolbar.rs`) join no group. The ADR holds its design; it was left to keep the
  change bounded, since the focus drop moves every editable-text scenario. Recorded in the same
  bullet.
- `TapRegion::maybe_group_of(ctx)` stands in for the block's `TapRegionGroup::maybe_of`: the
  group is a `flui-interaction` id, and the inherited value it reads is a `flui-widgets` type,
  so the reader sits on the widget.
- A region's callbacks take `&mut EventContext<'_>` as every other widget callback does, so a
  callback writes its state's signals; the cell opens one write per delivery from the
  `WriterSource` its state took in `create_state`.
- `crates/flui-runtime/src/ui_runtime/frame.rs` and `agent.rs` are unchanged: neither calls
  `dispatch_pointer_on`.
- The perf scenarios of a down and an up with no region, one and a thousand are not written,
  and `gh workflow run Perf` was not run: blessing their files needs the workspace features of
  `flui_testing::perf::BLESS_COMMAND`. `a_move_allocates_nothing_for_the_regions_of_its_contact`
  holds the move.
- A finding of `a_close_tells_regions_as_it_tells_arena_members`: for a close asked from inside
  a dispatch (the rows asked during a terminal and turned preserving), the up's sweep accepts a
  member before the close retires the contact ("member accepted"). The behaviour is the arena's
  and predates this change; the rows pin it as observed.

Tests not written, owed to the deviations: `an_open_menu_absorbs_no_pointer_beneath_it`,
`a_press_outside_a_menu_closes_it_at_release_whatever_its_length`,
`a_popup_route_keeps_the_dismissal_set_last`, `escape_closes_a_route_dismissed_outside`,
`the_dismiss_node_of_a_route_dismissed_outside_pops_it_once`,
`a_tap_outside_two_stacked_menus_closes_both`, `a_context_menu_swallows_the_press_that_closes_it`,
`a_context_menu_closes_when_an_ancestor_scrolls`, `a_menu_over_a_dialog_closes_on_a_tap_in_the_dialog`,
`a_tap_on_a_second_field_is_outside_the_first`,
`pressing_a_selection_handle_is_inside_the_fields_region`,
`tapping_the_selection_toolbar_is_inside_the_fields_region`,
`a_field_under_its_own_popup_still_hears_a_tap_outside_both`,
`a_covered_field_hears_nothing_through_its_overlays`. Two more need a down delivered before the
frame that a tree change asks for, which the scenario tester does not offer:
`a_region_marked_for_layout_at_the_down_still_hears` and
`a_down_before_a_pushed_route_is_built_is_classified_by_the_frame_on_screen`. The activation
tests are RC32's.

Tests written:

- `crates/flui-interaction/tests/tap_regions.rs`: `a_drag_that_starts_outside_reports_down_and_up_but_no_tap`,
  `a_contact_that_leaves_its_slop_and_returns_is_no_tap`,
  `a_secondary_button_outside_is_reported_with_its_button`,
  `two_contacts_outside_a_region_end_with_their_own_ids`,
  `a_wheel_a_pan_zoom_and_a_swipe_reach_no_region`,
  `a_region_hears_its_events_in_order_with_the_route`,
  `a_tap_inside_a_group_member_is_inside_every_member`,
  `an_up_is_classified_against_the_path_of_its_down`,
  `a_consumed_outside_tap_reaches_no_detector`,
  `a_drag_that_starts_outside_a_consuming_region_still_scrolls`,
  `a_consumed_outside_tap_cancels_no_listener`,
  `a_contact_held_on_its_down_reports_down_and_up_but_no_tap`,
  `a_first_click_inside_a_region_is_inside_it`,
  `a_click_that_only_activates_its_window_reaches_no_region`,
  `a_down_refused_for_identities_or_the_cap_reaches_no_region`,
  `a_down_the_tree_could_not_answer_reaches_no_region`,
  `a_down_whose_hit_test_panicked_is_outside_no_region`,
  `a_press_on_an_embedded_view_is_inside_the_region_around_it` (the pointer row),
  `a_scope_on_the_path_hides_the_regions_drawn_under_it`,
  `a_contact_that_ends_without_an_up_reports_cancel_once` (eleven rows),
  `a_close_tells_regions_as_it_tells_arena_members`, `a_claimed_hand_off_tells_no_region`,
  `a_contact_ended_from_a_down_callback_reports_its_terminal_once`,
  `a_second_down_from_a_region_callback_leaves_the_new_contact_whole`,
  `a_cancel_caused_by_a_down_callback_arrives_after_that_callback`,
  `a_region_mounted_during_a_contact_hears_nothing_of_it`,
  `a_region_whose_group_changes_during_a_contact_keeps_its_answer`,
  `a_panicking_outside_callback_leaves_the_registry_usable`; and
  `a_move_allocates_nothing_for_the_regions_of_its_contact` in `tests/pointer_route_hot_path.rs`.
- `crates/flui-objects/tests/harness/tap_region.rs`:
  `harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below`,
  `harness_tap_region_scope_marks_its_hit_entry`.
- `crates/flui-widgets/tests/tap_region.rs`: `a_tap_on_an_empty_part_of_a_region_is_inside_it`,
  `a_tap_on_an_overlay_above_a_region_is_outside_it`, `a_tap_inside_a_popup_is_inside_its_opener`,
  `a_press_on_the_opener_of_an_open_menu_is_inside_the_menu` (a popup that is a positioned
  region of the opener's group, since no route dismissed outside exists),
  `a_region_under_an_offstage_parent_hears_no_outside_tap`,
  `a_region_on_a_branch_that_is_not_shown_hears_no_outside_tap`,
  `a_region_attached_again_is_live_again` (moved by a `GlobalKey`; a `TapRegion` always builds
  the same render view, so its render object is never replaced while its state lives),
  `a_rebuilt_region_uses_its_new_callback_and_consume_flag`,
  `a_tap_in_a_dialog_reaches_no_region_beneath_it` (the same navigator, with and without a
  consuming region beneath; not a dialog of an enclosing navigator),
  `a_region_above_the_navigator_hears_a_tap_on_every_route` (a page and a dialog),
  `a_region_on_a_covered_page_hears_no_outside_tap`,
  `a_region_callback_writes_a_signal_through_its_context`.
- The ownership row "widget: consuming region / outside contact", run by
  `ownership_table_holds_for_touch_and_mouse`.

Lines broken by hand, each then restored: the modal route's content without its
`TapRegionScope` fails `a_tap_in_a_dialog_reaches_no_region_beneath_it` and
`a_region_above_the_navigator_hears_a_tap_on_every_route`; `owner.shows(id)` dropped from
`RegionCell::is_live` fails the offstage, branch and covered-page tests; the consume flag left
out of `apply_view` fails `a_rebuilt_region_uses_its_new_callback_and_consume_flag`;
`RenderTapRegion::hit_test` registering no entry of its own fails
`a_tap_on_an_empty_part_of_a_region_is_inside_it`; the ownership row's region built with
`consume_outside(false)` fails the row for both devices ("motion None").

Checks, with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`, one crate
at a time: `cargo fmt --all --check` clean; `cargo clippy -p <crate> --all-targets -- -D
warnings` clean for `flui-interaction`, `flui-rendering`, `flui-objects`, `flui-view`,
`flui-runtime`, `flui-widgets`, `flui-sdk`, `flui-testing`, `flui-material`, `flui-gallery` and
`flui`. `cargo test --no-fail-fast` passes for `flui-objects`, `flui-view`, `flui-runtime`,
`flui-widgets`, `flui-sdk`, `flui-testing`, `flui-material` and `flui-gallery`; for
`flui-interaction`, `flui-rendering` and `flui` every target passes but the trybuild suites,
whose mismatches are the diagnostics of `std` this session cannot print without `rust-src`:
`recognizer_stays_on_its_thread`, `builder_stays_on_its_thread`,
`recognizer_set_stays_on_its_thread` and `focus_identity_cannot_be_minted` (flui-interaction),
`box_child_layout_callback_stays_on_its_thread` (flui-rendering), and in `flui`'s
`thread_boundary_ui` `registering_a_bare_controller_does_not_compile`,
`owner_state_stays_on_its_thread`, `signal_stays_on_its_thread` and
`text_editing_controller_stays_on_its_thread`. `flui`'s `facade_consumer` rows failed once on a
full disk and pass on a rerun (11 passed). `tools/prose-check.sh` against the merge base prints
nothing. `tools/preflight.sh --no-mutants` (cargo-gamma is not installed): no edited
expectation; the one removed name still named is `is_shown_box`, in ADR-0424's context table and
"Decision" wording, design.md and this file, each of which records the private gate as it stood
when the exception was granted. Typos, taplo and lychee are not installed in this session.


### RC18

Built under ADR-0447 §9. The plan's files changed: `filter_quality` needed no field on
`ImageRegionPlacement` and no change to `image_placement.rs` or the sampler, since every image
op samples by the `filter_quality` of its `Paint` (ADR-0457), which `RenderImage` already sets.
The composed filter is `ColorFilter::ModeThenMatrix` in `crates/flui-painting/src/paint/image.rs`,
drawn on an image as kind 4 of `shaders/image_source_filter.wgsl` (`record/image_source.rs`) and as
a filter layer of two fused stages (`push_color_filter` in `layers/dispatcher/state_stack.rs`,
`save_layer_with_filter_stages` in `painter/layer.rs`). `RenderImage::set_invert_colors` and
`Image::invert_colors` hand the tint and the inversion to the draw as that one filter. The
`DrawOp` and `RecordedOp` size assertions are unchanged.

Tests: the facade's `image_paint_readbacks` rows `an_inverted_tinted_image_inverts_after_the_tint`
(the inversion alone, and after a source-in and a `Modulate` tint, with no layer beside the
draw) and `an_upscaled_image_is_sampled_by_its_filter_quality` (nearest at `None`, the texels
mixed at `Low`, `Medium` and `High`); `flui-objects`'
`harness_image_draws_its_tint_then_its_inversion_as_one_filter` and the inversion steps of
`harness_image_paint_properties_mark_paint_only_on_a_change`; `flui-widgets`'
`changing_an_images_inversion_repaints_it`; `flui-engine`'s
`a_filtered_image_is_what_the_filter_layer_over_it_draws` with a `ModeThenMatrix` row;
`flui-painting`'s `a_colour_filter_is_an_identity_at_one_value_of_its_kind` and
`transparent_black_predicates`. With the shader's kind 4 applying the matrix before the blend, the
first readback row fails ("the default mode … read [[0, 255, 0, 255], …], expected
[[255, 0, 255, 255], …]").

Checks: `cargo fmt --all` clean; clippy `--all-targets -- -D warnings` clean for `flui-painting`,
`flui-layer`, `flui-engine` (also with `testing`), `flui-objects`, `flui-widgets` and the facade's
`facade_it`; `cargo heli test --locked` passes for `flui-painting`, `flui-objects`, `flui-widgets`
(793, 31 ignored), `flui-engine --features testing --lib -- --test-threads 1` (1494) and the
facade's `image_paint_readbacks` on lavapipe.

### RC44

Pull request #4023. Tests: `flui-layer`'s `leader_placement` table, whose rows pin the
projection under an asymmetric perspective, a corner past the finite, a clip projected onto a
line, a cut along each axis, nesting to the depth an origin resolves and a link with no leader;
`flui-rendering`'s `leader_watch` module, whose
`a_watch_hears_a_move_past_rounding_and_not_one_within_it`,
`a_watch_hears_each_edge_of_its_clip_alone`, `a_stationary_clip_is_not_heard_at_a_new_scale_factor`,
`a_watch_keeps_a_sliver_of_clip_and_drops_one_of_no_area`,
`a_watch_compares_an_absent_origin_or_transform` and
`a_corner_past_the_finite_in_logical_pixels_has_no_origin` pin the comparison of readings;
`flui-widgets`' `visibility_observer` module (27 tests) and `selection_toolbar_placement`'s two
tests of the handles.

Mutation runs, `tools/preflight.sh`: at `8ad910c9c8b5`, 582 mutants, 368 killed, 212 survived;
at `5b5494fcdc3f`, 587 mutants, 496 killed, 89 survived, none reached by no test. The two tests
`a6a1abae3` adds or changes kill six of those 89, each broken by hand. The pull request's
`## Preflight` answers the other 83 by line: 39 equivalent or not reachable, 44 presentation
constants of the gallery page.

Checks, with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`, one crate at a time:
`cargo fmt --all --check` clean; clippy `--all-targets -- -D warnings` clean for `flui-layer`,
`flui-rendering`, `flui-widgets` and `flui-sdk`; `cargo heli test` passes for `flui-layer` (127),
`flui-widgets` (659, 30 ignored), `flui-sdk` (15) and flui-gallery's two catalog tests;
`flui-rendering` passes 352 with 1 ignored, its trybuild
`box_child_layout_callback_stays_on_its_thread` mismatching only in the `std` snippet this session
cannot print without `rust-src`.
`tools/prose-check.sh` prints nothing.

### RC22

Built: ADR-0452 §9 and §10, the rules of §11 for copy, cut and the primary selection, and the
value set by assistive technology of §6. `EditingText` and its handle `EditingSnapshot` are in
`crates/flui-widgets/src/text/editing_text.rs`, what one lock wrote in
`text/text_store/replaced.rs`. Tests, by the names of ADR-0452's "Confirmation":

- beside the type and the store: `text/editing_text/tests.rs` and `text_store/replaced.rs`;
- through the controller and a mounted field: `crates/flui-widgets/tests/editing_value.rs`.

Not built, in `docs/gaps.md`: §5 for `RenderEditable`, the chip's node of §6, and §11's children.
The field shows each placeholder as the U+FFFC its font draws and calls no
`PlaceholderContent::build`. The tests that wait for it are R14's harness rows,
`a_field_builds_one_inline_child_per_placeholder_in_its_value`,
`a_chip_removes_itself_through_its_handle`, `a_chip_with_a_remove_button_does_not_keep_its_controller`,
`a_chip_set_into_another_field_removes_itself_from_that_field`,
`deleting_the_first_of_two_chips_keeps_the_seconds_state`,
`a_chip_in_a_field_is_a_node_under_the_fields_node`,
`an_obscured_field_masks_a_placeholder_and_builds_no_child`, the child's state in
`undoing_a_deleted_chip_restores_its_id` and the `build` row of
`a_placeholders_content_runs_with_the_controller_released`. The gallery story and the rows owed on
devices come with it.
