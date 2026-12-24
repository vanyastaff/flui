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
  RC38, RC39 and RC24, one at a time, in that order where they meet. RC43 moves the four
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
| RC17 | The filter effect and the records of the effect order, `RenderColorFiltered`, `RenderImageFiltered` and their widgets | R11 | `flui-rendering`, `flui-engine` (tests), `flui-objects`, `flui-widgets` | RC16, RC0 | yes | in progress: ADR-0447 §8, §5 and the damage of §6 are built; the filter field of §1 and the walk of §6 are next |
| RC18 | `RenderImage` inversion and filter quality | R10 | `flui-painting`, `flui-engine`, `flui-objects`, `flui-widgets` | RC7, RC16 | yes | not started |
| RC19 | ADR: a paragraph lays out the boxes its spans embed, and an editing value holds its placeholders | R13, R14 | `docs/adr`, `docs/gaps.md` | — | with RC20 | not started |
| RC20 | Span children are `InlineSpan`s; a measured placeholder is tied to its child by its ordinal and shapes as an inline box | R13 | `flui-painting` and moved call sites | RC19 | yes | not started |
| RC21 | `RenderParagraph` inline children, the span builder, `Text::rich` and `RichText` | R13 | `flui-objects`, `flui-view`, `flui-widgets` | RC20, RC43 | | not started |
| RC22 | `RenderEditable` inline children; the editing value holds its placeholders' ids and is edited by range in the controller and the input session; the field builds its spans from it; the obscured field | R14 | `flui-objects`, `flui-widgets` | RC21 | | not started |
| RC23 | ADR: lazy children are requested by a typed key | R16 | `docs/adr`, `docs/gaps.md` | — | with RC24 | not started |
| RC24 | The request strategy, its element, retain set and pinned set take a key type | R16 | `flui-rendering`, `flui-view` | RC23 | yes | not started |
| RC25 | `RenderTwoAxisViewport`, the uniform-cell layout, `TwoAxisScrollView`, one contact on two owners | R16 | `flui-objects`, `flui-view`, `flui-widgets` | RC24, RC43 | | not started |
| RC26 | ADR: a sliver states a per-child paint transform, the list wheel is a sliver, and a notch is the snap policy's step | R15, R25 | `docs/adr`, `docs/gaps.md` | RC23 | with RC31 | not started |
| RC27 | `WheelGeometry`, `RenderSliverWheel`; the record's transform, opacity and two-part rule | R15 | `flui-objects`, `flui-view` | RC31, RC43 | | not started |
| RC28 | `ListWheelScrollView`, `WheelSnap`, `SnapPolicy::step` and the packet table in the scrollable, the looping wheel | R15 | `flui-widgets`, `flui-native` (the parity rows) | RC27 | | not started |
| RC29 | ADR: a native view is a scene node the host places | R17 | `docs/adr`, `docs/gaps.md` | owner decision | with RC30 | not started |
| RC30 | Native views, broken into tasks when RC29 is accepted | R17 | set by RC29 | RC29 | yes | not started |
| RC31 | The sliver per-child transform seam: the hook, the hit-test transform, a twice-painted child walked once | R15, R25 | `flui-rendering` | RC26 | yes | not started |
| RC32 | Tap regions, accessibility activations: one production door, a class for every action, classification by ancestry, regions told and no action stopped, the hand resolve-and-invoke form removed from the tests | R12 | `flui-protocol`, `flui-semantics`, `flui-interaction`, `flui-runtime`, `flui-testing`, `flui-widgets` (tests) | RC15 | | done |
| RC33 | `AnchoredPlacement`; the popup menu and the selection toolbar move onto it | R23 | `flui-widgets` | none | | done |
| RC34 | `RenderFirstThatFits`, `FirstThatFits` | R24 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC35 | The leading-run rule; `RenderWrap` with `max_runs`, an indicator and a keyed reserve; a stateful `Wrap` that relabels it on the split's wake | R22 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC36 | The `tracks` module; `TableColumnWidth` becomes `TrackSize` in every crate and package; `RenderTable` moves onto it | R21 | `flui-objects`, `flui-widgets`, `flui-sdk`, `flui-material` | none | | done |
| RC37 | `GeometryObserver`, a leader watch around its child | R19 | `flui-widgets` | none | | done |
| RC44 | `LeaderGeometry` reports the leader chain's transform and clip; `VisibilityObserver` with thresholds and a margin | R19 | `flui-rendering`, `flui-layer`, `flui-widgets` | RC37 | yes | done |
| RC38 | Sticky rows in `RenderSliverList` and `RenderSliverVariedExtentList`; the lazy element's one set kept outside the band | R20 | `flui-objects`, `flui-view`, `flui-widgets` | RC8, RC43 | | done |
| RC39 | `ItemEffect` on the four lazy slivers | R25 | `flui-objects`, `flui-view`, `flui-widgets` | RC31, RC38 | | not started |
| RC40 | The group layer, the blend mode on `PaintOpacity`, `RenderBlendGroup`, `RenderMask`, `BlendGroup`, `Mask` | R26 | `flui-layer`, `flui-engine`, `flui-rendering`, `flui-objects`, `flui-widgets` | RC16, RC17 | yes | not started |
| RC41 | `RenderGrid`, `GridParentData`, `Grid`, `GridCell` | R21 | `flui-objects`, `flui-widgets` | RC36, RC1, RC0 | | done |
| RC42 | `Virtualizer::splice`, which returns the anchor it moved with its correction, and `extent_of`; the module documentation states what the code does | R5, R6 | `flui-rendering` | none | defect fix | done |

"Defect fix" in the Gated column: the task edits a pipeline crate as a
defect fix (AGENTS.md, "Build what is accepted before designing further"); the owner confirms
that reading for RC42 in [design.md](design.md), "Decisions for the owner", 12 and 13. RC3
edits `flui-engine` on the same ground only if its readback row shows a seam. "With RCn": an
ADR for a pipeline crate, accepted before that code task starts ("Execution rules").

## Order and parallelism

1. **Gated:** each ADR first and its code
   after it is accepted: RC16, then RC17, then RC18 and RC40; RC19, then RC20, then RC21 and
   RC22; RC23, then RC24, then RC25; RC26 after RC23, then RC31, then RC27 and RC28, and RC39
   after RC31 and RC38; RC44 after RC37; RC15 after RC14 (its exception, decision 21, is written),
   then RC32, which is not gated. RC15, RC17, RC24, RC31, RC40 and RC44 each edit
   `flui-rendering`, and no two of them run at once unless their files in it differ (RC17 and
   RC40 share `traits/paint_effects.rs` and the same paragraphs of its `ARCHITECTURE.md`;
   RC24 is `context/layout.rs`; RC31 is `traits/render_sliver.rs`, the sliver hit-test
   context and two walks; RC44 is `pipeline/owner/leader_watch.rs` and one paragraph of the
   `ARCHITECTURE.md`; RC15 is `pipeline/owner/hit_test.rs` and `placement.rs`). RC42 is
   `virtualization/` alone and meets none of them. RC20 and RC18
   are `flui-painting` with different files; RC40 and RC44 are `flui-layer` with different
   files.
2. **`sliver_adaptor.rs` has one writer at a time:** RC38, then RC39; RC24 before or after
   the pair, never between a branch and its merge.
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

### RC17. Subtree filters — gated

- **What:** W13 as ADR-0447 decides it, in the order of its "What each change builds": the parameters
  and the kernel, the reach, the filter field. Closes the gap "No widget filters its subtree's colours
  or pixels". The records that state the effect order are rewritten for four effects.
- **Files outside `flui-objects` and `flui-widgets`:** in `flui-painting`, `paint/effect_parameter.rs`,
  `paint/device_kernel.rs`, `paint/effects.rs` (`local_reach`, `is_identity`) and `paint/image.rs`; in
  `flui-layer`, `layer/effect.rs` (`EffectReach`), `damage/closure.rs`, `scene/geometry/`,
  `scene/footprint.rs` and the filter arms of `damage/differ.rs`; in `flui-engine`, `layer_scope.rs`,
  `state_stack.rs`, `painter/layer.rs`, `painter/image_filter.rs`, the scene walk with its set of
  reported layers, and the readback rows; in `flui-rendering`, `traits/paint_effects.rs`, the walk's
  `reach.rs` and `effect_layers.rs`, and the sentences of `ARCHITECTURE.md` that state the order
  ("opacity, clip, transform, in that fixed nesting order") with the `ImageFiltered` row of "Deferred
  producers".
- **Owns:** those, `crates/flui-objects/src/proxy/color_filtered.rs`, `image_filtered.rs`
  (new), `crates/flui-objects/tests/harness/filters.rs` (new),
  `crates/flui-widgets/src/paint/color_filtered.rs`, `image_filtered.rs` (new), the gap entry.
- **Tests:** those ADR-0447's "Confirmation" names for §1, §2, §5, §6, §7 and §8, and
  `a_filtered_subtree_is_hit_where_it_is_laid_out`. `rg 'opacity, clip, transform'` across `crates/`
  and `docs/` finds no sentence that gives three effects as the whole order.
- **Traps:**
  - a group's region is asked of `Geometry::filter_inputs`, which leaves out the pixel a moving
    translation carries its content by →
    `a_group_over_a_moving_translation_keeps_the_pixel_it_carries`
  - a sigma patched inside a boundary leaves the boundary's kept reach with the old margin, and one
    patched away leaves chunks cut under an open cull →
    `a_growing_sigma_paints_its_boundary_once_a_step`,
    `a_boundary_whose_blur_grew_is_placed_by_its_new_halo`,
    `an_image_filter_that_gains_or_loses_a_kernel_repaints`
  - a boundary served by a patch before the one above it is refused is placed by the reach it had, and
    what grew below it is left out → `a_boundary_below_a_refused_patch_is_placed_by_the_reach_it_has`
  - a program fills the device box around its input, which under a turn is wider than the input's own →
    `a_tiled_blur_is_never_left_out`, its program row, and
    `a_clip_that_misses_a_programs_input_keeps_what_it_draws_under_a_turn`
  - an image filter's output region taken from the reach of its input cuts the halo →
    `a_blurs_output_region_holds_its_halo`
  - a blur and a magnifier folded in device pixels leave out the scale above the node →
    `a_stored_bound_covers_a_blur_under_any_map_above_it`, its composed row
- **Checks:** clippy and nextest for `flui-rendering`, `flui-objects`, `flui-widgets`,
  `flui-engine` (readback suites at one test thread).
- **Owed on devices:** the readback rows run on lavapipe; a filtered subtree on each host's
  GPU backend is a row of `platform-parity.toml`.
- **Depends:** RC16, RC0 **Size:** M

### RC18. Image inversion and filter quality — gated

- **What:** W7, the gated half.
- **Frozen-crate files:** `crates/flui-painting/src/paint/image.rs` (a composed
  `ColorFilter`), `display_list/payload.rs` (`filter_quality` on `ImageRegionPlacement`),
  `image_placement.rs`; the image sampler in `flui-engine`.
- **Owns:** those and `render_image.rs`, `image.rs` after RC7.
- **Tests:** `an_inverted_tinted_image_inverts_after_the_tint`,
  `an_upscaled_image_is_sampled_by_its_filter_quality`; the size assertions on `DrawOp` and
  `RecordedOp` unchanged.
- **Checks:** clippy and nextest for `flui-painting`, `flui-engine`, `flui-objects`,
  `flui-widgets`.
- **Depends:** RC7, RC16 **Size:** M

### RC19. ADR: inline boxes

- **What:** the ADR of W14: the span tree, the ordinal that ties a measured placeholder to
  its child in a paragraph, the placeholder's two size forms, where measurement sits,
  intrinsics and dry layout, no implicit scaling, the semantics order and label, and the
  editing value: one type that holds the text and an id per U+FFFC, changed only by a range
  replace and `insert_placeholder`, held by the controller and by the input session's
  document; the field building its spans from it; the obscured field. Written when RC20 may
  start.
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC20, RC21 and RC22 remove. **Depends:** — **Size:** M

### RC20. Span children and inline-box shaping — gated

- **What:** W14 in `flui-painting`: `TextSpan.children` becomes `Vec<InlineSpan>`; the two
  size forms of `PlaceholderSpan`, `Measured` without a payload, and `PlaceholderOrdinal`; a
  placeholder is an inline box to Parley and one position in the text; `TextPainter` takes a
  slice of `PlaceholderDimensions` in ordinal order and returns one `Option` of a rectangle
  per measured placeholder in the same order, and answers a missing dimension with a typed
  error. `PlaceholderDimensions` gets its consumer and its line in `typography/README.md`
  is corrected. `PlaceholderSpan` keeps `PartialEq` and its `serde` form. Every user of the
  old child type and of `PlaceholderSpan`'s fields in the workspace moves in this change.
- **Frozen-crate files:** `crates/flui-painting/src/typography/text_spans.rs`,
  `typography/README.md`, `text_painter/measure.rs` and the painter's layout entry,
  `parley_text/shape.rs`.
- **Owns:** those, and each call site the compiler names (expected in `flui-objects/src/text/`
  and `flui-widgets/src/text/`).
- **Tests:** in `crates/flui-painting/tests/`: `a_placeholder_takes_one_text_position`,
  `a_nested_placeholder_reserves_its_box_on_the_line`,
  `a_truncated_placeholder_has_no_box_and_a_later_one_keeps_its_own`,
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

### RC21. Paragraph inline children

- **What:** W14 in `flui-objects` and `flui-widgets`: `InlineBoxes` over `SliverParts`,
  `RenderParagraph` with `Arity = Variable` and its check of the children against the
  measured placeholders, the span builder, the multi-child element for `RichText`,
  `Text::rich`.
- **Owns:** `crates/flui-objects/src/text/inline_boxes.rs` (new), `paragraph.rs`,
  `crates/flui-objects/tests/harness/inline_children.rs` (new),
  `crates/flui-widgets/src/text/` (the span builder, `rich_text.rs`, `text.rs`), an element in
  `flui-view` if the multi-child render view needs one.
- **Tests:** R13's ten harness rows and six widget tests, as named there.
- **Checks:** clippy and nextest for `flui-objects`, `flui-widgets`, `flui-view`.
- **Depends:** RC20, RC43 **Size:** L

### RC22. Editable inline children

- **What:** W14 for `RenderEditable`, on `InlineBoxes`: the caret, selection and deletion
  rules of R14. The editing value becomes the type RC19 decides (working name
  `EditingText`): the text with one `PlaceholderId` per U+FFFC, changed by `replace(range,
  &str)` and `insert_placeholder`. `ControllerInner.text` and the session document's
  `Doc.text` are both that type, `SessionWrite` carries it, and the controller's write
  methods become calls of `replace`. The field builds its span tree from the value, asks an
  inline-child builder for each `PlaceholderId` and keys the child by it. An obscured field
  masks a placeholder and builds no child.
- **Owns:** `crates/flui-objects/src/text/editable.rs` and `text/editable/`, its harness rows;
  `crates/flui-widgets/src/text/editing_text.rs` (new), `controller.rs` (the stored value and
  its write methods), `text_store.rs` (the document's text and the write-back),
  `crates/flui-widgets/src/text/editable_text/field_view.rs` and `obscuring.rs`, the
  inline-child builder beside them.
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

- **What:** W16's contract. The lazy slivers keep `usize` and their behaviour; the change is
  proven by their existing rows staying green.
- **Frozen-crate files:** `crates/flui-rendering/src/context/layout.rs` (the request and
  retain entries) and the erased context behind them.
- **Owns:** those, `crates/flui-view/src/element/sliver_adaptor.rs`, `sparse_children.rs` and
  the lazy slivers' files beside them. The set kept outside the band (RC38, if it has
  landed) becomes a set of keys the retain set names.
- **Tests:** the rows of `family_sliver_lists` and the lazy-list widget suites unchanged;
  in `flui-rendering`'s tests, `a_keyed_request_builds_the_child_for_its_key`,
  `a_retain_set_drops_only_the_children_outside_it`,
  `two_keyed_children_moved_onto_each_other_are_swapped`.
- **Checks:** clippy and nextest for `flui-rendering`, `flui-view`, `flui-objects`,
  `flui-widgets`.
- **Depends:** RC23; not at the same time as RC38 or RC39 (`sliver_adaptor.rs`) **Size:** L

### RC25. Two-axis viewport

- **What:** W16: `Vicinity`, `TwoAxisLayout`, `RenderTwoAxisViewport<L>`, the uniform-cell
  layout with pinned rows and columns, `TwoAxisScrollView` with `DiagonalDrag`. The first
  step of the widget is the entry in `scroll_owner.rs` that begins, updates and ends one
  contact on two owners under one `FirstPanic`, with its two tests.
- **Owns:** `crates/flui-objects/src/sliver/viewport/two_axis.rs` (new),
  `crates/flui-objects/tests/harness/two_axis_viewport.rs` (new), a keyed element in
  `flui-view`, `crates/flui-widgets/src/scroll/two_axis_scroll_view.rs` (new) and its test
  module; the two-owner entry in `crates/flui-widgets/src/scroll/scroll_owner.rs`.
- **Tests:** R16's harness rows and widget tests, as named there.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view`, `flui-widgets`.
- **Depends:** RC24, RC43 **Size:** L

### RC26. ADR: a sliver's per-child transform, and the wheel

- **What:** the ADR of W15 and of the seam of [design.md](design.md), written after RC23 is
  accepted, because a wheel keyed by a signed index on the typed-key seam is one of its
  options. It weighs the two forms with the costs of [design.md](design.md), "Decisions for
  the owner", 2, works the reverse group's arithmetic for the looping wheel before it is
  accepted and names the fallback. It records the notch: `SnapPolicy::step` beside
  ADR-0209 §9's `target`, the one `WheelMotion` target, and the table of packets per host.
  Written when RC31 may start.
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC31, RC27 and RC28 remove. **Depends:** RC23 **Size:** M

### RC31. The sliver per-child transform seam — gated

- **What:** [design.md](design.md), "A sliver states a per-child paint transform":
  `RenderSliver::apply_paint_transform` and its blanket forwarding; the sliver hit-test
  context's transform reaching the driver; the input-region and presented-node walks visiting
  a twice-painted child once.
- **Frozen-crate files:** `crates/flui-rendering/src/traits/render_sliver.rs` and the blanket
  forwarding to `RenderObject`; `protocol/sliver_protocol.rs` (`push_transform`,
  `pop_transform`); `pipeline/owner/input_regions.rs`, `presented.rs`.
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

### RC40. Blend group and mask — gated

- **What:** W26 as ADR-0447 §3 and §4 decide it: `GroupComposite` with every reader of a composite,
  the blend mode on `PaintOpacity`, `RenderBlendGroup`, `RenderMask`, `BlendGroup`, `Mask`. The
  records that state the composite are rewritten.
- **Files outside `flui-objects` and `flui-widgets`:** in `flui-layer`, `layer/opacity.rs`,
  `inspect.rs` and the opacity arm of `damage/differ.rs`; in `flui-engine`, `layers/compositor.rs`,
  `record/command_ir.rs`, `painter/layer.rs`, `painter/opacity_elision.rs` and
  `painter/shader_mask.rs`; in `flui-rendering`, `traits/paint_effects.rs`, `context/paint.rs`, the
  walk's `reach.rs` (`ScopeReach::of`), `audit/backdrop.rs`, `pipeline/owner/presented.rs` and the
  "`blend` on `PaintOpacity`" row of "Deferred producers" in `ARCHITECTURE.md`.
- **Owns:** those, `crates/flui-objects/src/proxy/blend_group.rs`, `mask.rs` (new),
  `crates/flui-objects/tests/harness/blend_group.rs` (new),
  `crates/flui-widgets/src/paint/blend_group.rs`, `mask.rs` (new).
- **Tests:** `a_blend_group_blends_as_a_whole_with_what_is_behind_it`,
  `a_half_transparent_blend_group_composites_once_against_the_page`,
  `children_of_a_blend_group_do_not_blend_with_the_backdrop`,
  `a_mask_multiplies_its_content_by_the_masks_alpha`,
  `a_mask_at_a_fractional_offset_leaves_no_edge`, `a_masked_subtree_is_hit_where_its_content_is`,
  `a_mask_child_is_not_hit_or_published`; a perf scenario held by
  `flui_testing::perf::Baselines` for one group.
- **Checks:** clippy and nextest for `flui-layer`, `flui-engine`, `flui-rendering`,
  `flui-objects`, `flui-widgets` (readback suites at one test thread).
- **Owed on devices:** the readback rows run on lavapipe; a blend group and a mask on each
  host's GPU backend are rows of `platform-parity.toml`.
- **Depends:** RC16, RC17 **Size:** L

## Validation evidence

Each task records here the final names of its tests, the commands it ran with their results, and
the pull request. The sections and evidence of the tasks marked done in "Status" are in this file
at [`ac1a617`](https://github.com/vanyastaff/flui/blob/ac1a6179b47a8918d42bff25382ba56f129c9532/docs/plans/specs/render-object-coverage/tasks.md).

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
  route's page fills its overlay (`ContextMenuArea`'s page is a `CustomSingleChildLayout` the
  size of the overlay), so a region around the page would hear every press inside and no outside
  tap would close the menu. Recorded in the §5 bullet of `docs/gaps.md`. The section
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
