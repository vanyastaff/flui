# render-object-coverage: tasks

- **Status:** In progress — requirements and design approved by the owner on 2026-11-25, the decisions in design.md as recommended; the table below records each task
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
- **Gated tasks** (G1) are marked *gated* with the frozen-crate files they need. None starts
  while ADR-0304 or ADR-0305 has a bullet in
  [gaps.md](../../../gaps.md#accepted-adr-sections-not-built-yet), unless the owner writes an
  exception beside the task here. A task that edits no frozen crate and depends on a gated one
  is not gated; it waits on its dependency.
- **An ADR task is a design change:** it is read with the design lenses before it merges
  (AGENTS.md, "Before a merge"), and the code tasks it blocks do not start until it is
  accepted. It merges `Proposed`. The change that accepts it writes the `Supersedes:` and
  `Superseded-by:` pair, leaves the superseded record's text as it is, and adds one bullet per
  unbuilt section under "Accepted ADR sections not built yet" of
  [gaps.md](../../../gaps.md#accepted-adr-sections-not-built-yet); each code task removes the
  bullets it builds, and the last writes `Implemented` on the record.
- **An ADR for a frozen pipeline waits with its code.** RC16, RC19, RC23, RC26 and RC29
  decide in `flui-layer`, `flui-rendering`, `flui-painting` or `flui-engine`. Each is written
  when its first code task may start: the freeze has lifted, or the owner has written an
  exception beside that task here. RC14 decides in no frozen crate and is written now.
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
| RC16 | ADR: a subtree's filter and its group blend are paint effects | R11, R26 | `docs/adr`, `docs/gaps.md` | — | with RC17 | not started |
| RC17 | The filter effect and the records of the effect order, `RenderColorFiltered`, `RenderImageFiltered` and their widgets | R11 | `flui-rendering`, `flui-engine` (tests), `flui-objects`, `flui-widgets` | RC16, RC0 | yes | not started |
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
| RC32 | Tap regions, accessibility activations: one production door, a class for every action, classification by ancestry, regions told and no action stopped, the hand resolve-and-invoke form removed from the tests | R12 | `flui-protocol`, `flui-semantics`, `flui-interaction`, `flui-runtime`, `flui-testing`, `flui-widgets` (tests) | RC15 | | in review |
| RC33 | `AnchoredPlacement`; the popup menu and the selection toolbar move onto it | R23 | `flui-widgets` | none | | done |
| RC34 | `RenderFirstThatFits`, `FirstThatFits` | R24 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC35 | The leading-run rule; `RenderWrap` with `max_runs`, an indicator and a keyed reserve; a stateful `Wrap` that relabels it on the split's wake | R22 | `flui-objects`, `flui-widgets` | RC43 | | done |
| RC36 | The `tracks` module; `TableColumnWidth` becomes `TrackSize` in every crate and package; `RenderTable` moves onto it | R21 | `flui-objects`, `flui-widgets`, `flui-sdk`, `flui-material` | none | | done |
| RC37 | `GeometryObserver`, a leader watch around its child | R19 | `flui-widgets` | none | | done |
| RC44 | `LeaderGeometry` reports the leader chain's transform and clip; `VisibilityObserver` with thresholds and a margin | R19 | `flui-rendering`, `flui-layer`, `flui-widgets` | RC37 | yes | not started |
| RC38 | Sticky rows in `RenderSliverList` and `RenderSliverVariedExtentList`; the lazy element's one set kept outside the band | R20 | `flui-objects`, `flui-view`, `flui-widgets` | RC8, RC43 | | done |
| RC39 | `ItemEffect` on the four lazy slivers | R25 | `flui-objects`, `flui-view`, `flui-widgets` | RC31, RC38 | | not started |
| RC40 | The group layer, the blend mode on `PaintOpacity`, `RenderBlendGroup`, `RenderMask`, `BlendGroup`, `Mask` | R26 | `flui-layer`, `flui-engine`, `flui-rendering`, `flui-objects`, `flui-widgets` | RC16, RC17 | yes | not started |
| RC41 | `RenderGrid`, `GridParentData`, `Grid`, `GridCell` | R21 | `flui-objects`, `flui-widgets` | RC36, RC1, RC0 | | done |
| RC42 | `Virtualizer::splice`, which returns the anchor it moved with its correction, and `extent_of`; the module documentation states what the code does | R5, R6 | `flui-rendering` | none | defect fix | done |

"Defect fix" in the Gated column: the task edits a frozen crate and the freeze admits it as a
defect fix (AGENTS.md, "Build what is accepted before designing further"); the owner confirms
that reading for RC42 in [design.md](design.md), "Decisions for the owner", 12 and 13. RC3
edits `flui-engine` on the same ground only if its readback row shows a seam. "With RCn": an
ADR for a frozen pipeline, written when that code task may start ("Execution rules").

## Order and parallelism

1. **RC0 first.** Every task that adds a harness row depends on it.
2. **Then, in parallel** (file sets are disjoint): RC1, RC2, RC5, RC6, RC7, RC13, RC33, RC36,
   RC37, RC42, and the one ADR task that is written now, RC14.
3. **After RC1:** RC43, and RC41 once RC36 has landed. **After RC43:** RC34, and RC10 and
   RC35 in parallel (RC35 owns `wrap.rs` after RC1 leaves it). **After RC43 and RC2:** RC3,
   then RC4. **After RC2:** RC12. **After RC10:** RC11.
4. **After RC42 and RC43:** RC8. **After RC8:** RC9 and RC38 one after the other, in either
   order: both edit `virtualized_band.rs`.
5. **Gated, once the freeze lifts or an exception is written,** each ADR first and its code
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
6. **`sliver_adaptor.rs` has one writer at a time:** RC38, then RC39; RC24 before or after
   the pair, never between a branch and its merge.
7. **RC29 waits for the owner.**

Files edited by tasks that do not depend on each other are rebased, not owned twice:
`crates/flui-widgets/src/navigator/page_route.rs` (the popup's group in
RC15), `crates/flui-widgets/src/popup_menu.rs` (the placement in RC33, passing the opener's
group in RC15) and `crates/flui-widgets/src/text/selection_menu/toolbar.rs` (the placement in RC33,
joining the field's group in RC15). Whoever lands second rebases.

The cheapest tasks are RC2, RC6, RC7 and RC33, then RC4 and RC34; RC5 and RC37 are
`flui-widgets` alone.

## Tier A, ungated

### RC0. The harness reads its families from more than one file

- **What:** W1. The guard's matching moves into one function, `rows_naming`, with W1's three
  rules: a row is a column-0 `fn harness_` under any visibility with no attribute over it and
  no block comment opened above it, and ends at its closing column-0 `}` (W1, rule 1); a type
  counts only as a whole identifier; a family file counts only when its name is in
  `family_files![..]` and it is mounted (W1, rule 3). `family_files_are_mounted_and_listed` reads `tests/harness/` and
  takes a directory that does not exist as the empty set, which is what this task leaves. A
  type
  the substring match covered only through a longer name gets its own row here. No existing
  row moves. `docs/testing.md` links `RENDER_OBJECT_TYPES` instead of saying "81".
- **Owns:** `crates/flui-objects/tests/render_object_harness.rs` (the guards and the module
  list), the harness paragraph of `docs/testing.md`, `crates/flui-objects/README.md` (its
  copied counts and its Families table), the family list of `crates/flui-objects/src/lib.rs`
  (its module docs), the `tempfile` dev-dependency in `crates/flui-objects/Cargo.toml` and its
  line in `Cargo.lock`, and the header coverage map of the harness (a new render type adds its
  row there: `coverage_map_lists_every_render_object_type` requires it). It creates no directory:
  `crates/flui-objects/tests/harness/` appears with RC1's first family file.
- **Tests:** `the_guard_counts_a_pub_row_of_a_family_file`,
  `the_guard_ends_a_row_at_its_own_end`,
  `the_guard_skips_a_row_the_compiler_does_not_build`,
  `the_guard_refuses_a_name_inside_a_longer_one`,
  `the_guard_refuses_a_family_file_that_is_not_mounted`,
  `the_mount_check_takes_a_missing_directory_as_no_files`,
  `the_mount_check_sorts_the_stems`,
  `the_mount_check_refuses_a_directory_it_cannot_list`, each over literal sources or a
  temporary directory and each failing with the matcher reverted;
  `a_family_entry_is_the_file_its_name_mounts` over the expansion of `family_files!`;
  `the_family_macro_reads_the_family_directory`; `coverage_map_lists_every_render_object_type`;
  `family_files_are_mounted_and_listed`; the two existing guards pass.
- **Checks:** clippy and nextest for `flui-objects`; the `checks` job's document steps (typos,
  lychee, unmounted-tests).
- **Depends:** — **Size:** S

### RC1. The shown answer: the overflow record

- **What:** W2's first task and the seam of [design.md](design.md), "The shown answer".
  `crates/flui-objects/src/shown.rs` with `OverflowClip` (`begin`, `commit(ctx, ..)`,
  `leaves`, `clip`). It replaces the `has_visual_overflow` field of `RenderStack`,
  `RenderIndexedStack`, `RenderWrap`, `RenderFittedBox`, `RenderAnimatedSize` and
  `RenderConstraintsTransformBox`, and the private flag of `RenderAnimatedInset`: each one's
  `perform_layout` is `begin`, its own `lay_out`, `commit`; each reports the clip from
  `describe_approximate_paint_clip` and answers `has_visual_overflow()` from the record.
  `commit` stores an answer only for a pass the walk accepts: a pass in which a descendant
  was degraded to a stand-in, or whose size `validate_layout_output` refuses, keeps the clip
  `begin` wrote until the box lays out again. The pipeline does not lay the box out again
  when a descendant recovers below a relayout boundary; that defect is recorded in
  `docs/gaps.md` ("A layout that recovers below a relayout boundary leaves the nodes above it
  degraded") and left to the pipeline. The generic shared row and the guard that every keeper of
  a record runs it are added to the harness. The gap entry narrows to the toolbar ("A
  toolbar's overflow clip cuts off paint but not semantics or input regions"), which still
  clips from a flag of its own. "Mapping decisions" records the contract and the hit rule of
  an unclipped overflow.
- **Owns:** `crates/flui-objects/src/shown.rs` (new), `layout/stack.rs`, `wrap.rs`,
  `fitted_box.rs`, `animated_size.rs`, `constraints_transform_box.rs`, `animated_inset.rs`;
  `crates/flui-objects/tests/harness/shown.rs` (new); that entry of `docs/gaps.md` and the
  new entry for the pipeline's recovery defect; the clip docs of the `Stack`, `IndexedStack`,
  `Wrap`, `FittedBox`, `AnimatedSize` and `UnconstrainedBox` widgets; the overflow probe of
  `crates/flui-testing/src/widgets.rs` and its test,
  `crates/flui-widgets/tests/overflow_probe.rs` (new); in `crates/flui-widgets/tests/`, the
  doc of the fitted-box case in `semantics.rs` and the stack case of
  `system_gesture_exclusion.rs`, sized so the stack's clip keeps every region; in
  `flui-rendering`, the `docs/TESTING.md` section on reading an overflow answer, the
  overflow-gated clips of `ARCHITECTURE.md` (the paint-scope producers and the deferred
  producers' row), and two stale comments in `src/testing/harness.rs` and `src/testing.rs`,
  which change no code there.
- **Tests:** R2's rows for the seven overflow objects, as named there, among them
  `harness_overflow_clip_publishes_what_a_clip_rect_publishes`; the shared row and the
  semantics row for each; `harness_an_overflow_box_clips_after_a_size_the_walk_refuses`,
  `harness_an_indexed_stack_answers_through_a_hidden_child_that_fails`,
  `harness_a_child_that_fits_exactly_does_not_clip`,
  `harness_an_animated_size_serves_the_baseline_of_the_child_it_laid_out`,
  `every_keeper_of_a_shown_record_runs_the_shared_row`,
  `the_keeper_guard_finds_a_record_field_in_literal_source` and, in `flui-widgets`,
  `the_overflow_probe_reads_every_box_that_clips_at_its_overflow`.
- **Checks:** clippy and nextest for `flui-objects`, `flui-widgets` and `flui-testing` (the
  objects' widgets and the overflow probe have tests in `flui-widgets`); `flui-rendering`'s
  for its harness documentation.
- **Depends:** RC0 **Size:** M

### RC43. The shown answer: the per-child record and the lazy slivers `main` has

- **What:** W2's second task. `SliverParts` and `PartsBuilder` as far as they have callers:
  parts with a slot and a clip, the announced slots, the sliver frame and its hit mapping,
  `begin` and `commit`. `PinnedChildren::lay_out` announces the slots it lays out on the pass;
  its `slots` field, `is_pinned_slot` and `clear_slots` are deleted. `RenderSliverCarousel` moves from
  its private `Shown` table, and `RenderSliverList`, `RenderSliverFixedExtentList` and
  `RenderSliverGrid` from `is_pinned_slot`, onto the record, their pinned slots announced. The
  three slivers then show only what their last layout showed (design-parity.md, "Shape, second
  task"). The record "Lazy slivers lay out a pinned child outside the band" of
  `crates/flui-objects/ARCHITECTURE.md` is rewritten for the three states. The last step is
  `rg 'is_pinned_slot|clear_slots' crates/ docs/adr/` with no hit left.
- **Owns:** the `SliverParts` half of `crates/flui-objects/src/shown.rs`,
  `sliver/pinned.rs`, `sliver/carousel/render.rs`, the readers (`paint`, `hit_test`, the
  semantics visit, the clip hooks) and the `perform_layout` wrapper of `sliver_list.rs`,
  `sliver_fixed_extent_list.rs` and `sliver_grid.rs`; that paragraph of the
  `ARCHITECTURE.md`; its rows in `tests/harness/shown.rs`.
- **Tests:** R2's rows for the per-child record, as named there, with the failed-layout row,
  the shared row and the pinned-slot row run for each of the four slivers; their existing
  rows and ADR-0265's tests unchanged.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view` and `flui-widgets`.
- **Depends:** RC1; before RC8, which edits the walk's call in `sliver_list.rs` **Size:** M

### RC2. The sliver pass-through base

- **What:** W3, the pass-through half: `sliver/pass_through.rs`, crate-visible; the seven
  pass-through slivers (the six of `sliver/` and `RenderSliverSubtreeAnchor` in `proxy/`) call
  the shared rules, the layout rule taking the child's constraints as a parameter. No
  behaviour change, so `RenderSliverOffstage` keeps forwarding its own hit position to the
  child (the walk's override path) instead of the hit rule's layout offset, which in a reversed
  axis re-derives the position through both paint extents. `MaxPaintRect` is not built here:
  it is `pub(crate)` and its first caller is RC3, which brings it.
- **Owns:** the new file, `sliver_semantics.rs`, `sliver_ignore_pointer.rs`,
  `sliver_opacity.rs`, `sliver_offstage.rs`, `sliver_animated_opacity.rs`,
  `sliver_constrained_cross_axis.rs` under `crates/flui-objects/src/sliver/`; the
  `RenderSliver` implementation of `crates/flui-objects/src/proxy/subtree_anchor.rs`;
  `crates/flui-objects/tests/harness/sliver_pass_through.rs` (new) and the seven types' rows of
  the harness header's coverage map; W3 of [design-parity.md](design-parity.md).
- **Tests:** the existing rows of `family_sliver_wrappers` unchanged and green. The change is a
  refactoring, so its evidence is the mutation run over the two shared rules and their call
  sites: each mutant is caught by an existing row or by a row of the family file
  `tests/harness/sliver_pass_through.rs`, each one table over the seven objects:
  `harness_a_childless_sliver_proxy_has_zero_geometry`,
  `harness_a_sliver_proxy_reports_its_child_geometry_and_passes_hits_to_it` (the four axis
  directions) and `harness_a_sliver_proxy_forwards_its_child_correction_unless_hidden`.
- **Checks:** clippy and nextest for `flui-objects`.
- **Depends:** RC0 **Size:** S

### RC3. Sliver clips

- **What:** W4 and the rectangle half of W3. `MaxPaintRect` (`sliver/max_paint_rect.rs`),
  `RenderSliverClip<S>` with its two aliases, `ClipOverlapBehavior`, widgets `SliverClipRect`
  and `SliverClipRRect`. The generic root joins the export guard's exclusion list.
- **Owns:** `crates/flui-objects/src/sliver/max_paint_rect.rs`, `sliver_clip.rs` (new),
  `crates/flui-objects/tests/harness/sliver_clip.rs` (new),
  `crates/flui-widgets/src/scroll/sliver_clip.rs` (new), its test module.
- **Tests:** `harness_sliver_clip_rect_follows_the_pinned_edge`,
  `harness_sliver_clip_rrect_preserves_its_shape_under_an_overlap`,
  `harness_sliver_clip_rejects_a_hit_outside_the_clip`,
  `harness_sliver_clip_of_an_unbounded_child_is_finite`,
  `harness_sliver_clip_under_a_narrowed_cross_axis_takes_the_narrow_extent`, each over the four
  axis directions; the readback row
  `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`; widget test
  `a_pinned_header_keeps_a_following_clip_at_its_edge` (a persistent header and the child-sized
  one of RC10 in one table).
- **If the readback row shows a seam:** the object is not changed. The defect is the engine's
  clip snapping (ADR-0098 §6); it is fixed in `flui-engine` in a pull request of its own, as
  a defect fix with the row as its test, or listed in `docs/gaps.md` with the row marked as
  the evidence, and this task lands without it.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`; the readback suite at
  one test thread.
- **Owed on devices:** the seam row runs on lavapipe; two adjacent clipped slivers at a
  fractional offset on each host's GPU backend are a row of `platform-parity.toml`.
- **Depends:** RC43 (the sliver frame), RC2 **Size:** M

### RC4. Decorated sliver

- **What:** W5.
- **Owns:** `crates/flui-objects/src/sliver/sliver_decorated.rs` (new),
  `crates/flui-objects/tests/harness/sliver_decorated.rs` (new),
  `crates/flui-widgets/src/scroll/decorated_sliver.rs` (new).
- **Tests:** `harness_decorated_sliver_covers_its_whole_scroll_extent`,
  `harness_decorated_sliver_over_an_unbounded_list_is_finite`,
  `harness_decorated_sliver_paints_nothing_when_its_child_is_invisible`,
  `harness_decorated_sliver_rounds_its_real_ends_not_the_visible_slice`,
  `harness_decorated_sliver_around_a_pinned_child_follows_it`,
  `harness_decorated_sliver_paints_where_its_position_says`; widget tests
  `a_decorated_slivers_shadow_is_cut_by_the_viewport_clip` and
  `a_decorated_sliver_widget_configures_its_render_object`; RC3's readback rows gain the
  two-decorated-slivers case.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC3 (for `MaxPaintRect`) **Size:** S

### RC5. `BlockSemantics` and `SliverVisibility`

- **What:** W6, the two compositions. `rg BlockSemantics` has two hits outside this spec.
  `packages/flui-material/src/drawer.rs` ("Deferred, and named") says FLUI has no
  `BlockSemantics` and is corrected. The other,
  `docs/adr/ADR-0020-transition-modal-route-seam.md` ("Not carried: … `BlockSemantics`"),
  lists what the modal route carries, which this task does not change, and stays.
- **Owns:** `crates/flui-widgets/src/semantics/block_semantics.rs` (new),
  `crates/flui-widgets/src/scroll/sliver_visibility.rs` (new), their test modules; the doc
  comment in `packages/flui-material/src/drawer.rs`; the sliver form of `ExcludeFocus` in
  `crates/flui-widgets/src/interaction/focus.rs` and the replacement docs of
  `crates/flui-widgets/src/interaction/visibility.rs`.
- **Tests:** `block_semantics_hides_what_was_painted_before_it`,
  `removing_block_semantics_restores_earlier_siblings_with_their_ids_and_text`,
  `a_hidden_sliver_takes_no_extent_and_no_hits`,
  `a_hidden_sliver_that_maintains_size_keeps_its_extent`,
  `a_hidden_sliver_that_maintains_semantics_is_still_published`,
  `a_hidden_offstage_sliver_mutes_its_animations_unless_it_maintains_them`,
  `toggling_visible_keeps_state_only_in_a_retained_sliver`,
  `a_hidden_sliver_shows_its_replacement`, `a_hidden_retained_sliver_gives_up_focus`,
  `a_switch_without_the_one_it_requires_does_not_build_in_a_debug_build`.
- **Checks:** clippy and nextest for `flui-widgets`; clippy for `flui-material` (a doc comment
  changed).
- **Follow-up:** neither widget has a production caller here. The first callers of
  `BlockSemantics` are the material `Drawer` and `BottomSheet` wrapping their panels in it, the
  catalog row "`BottomSheet`, `Drawer` semantics" of [design.md](design.md), "What the catalogs
  need from the render layer", a catalog task outside this spec. `SliverVisibility` has no
  caller in `crates/` or `packages/` and no catalog row of design.md needs one: like
  `Visibility`, which no framework widget calls either, it is for applications, and no
  follow-up gives it a production caller.
- **Depends:** — **Size:** S

### RC6. Overflow bar

- **What:** W6, `RenderOverflowBar` and `OverflowBar`.
- **Owns:** `crates/flui-objects/src/layout/overflow_bar.rs` (new),
  `crates/flui-objects/tests/harness/overflow_bar.rs` (new),
  `crates/flui-widgets/src/layout/overflow_bar.rs` (new) and its test module
  `crates/flui-widgets/tests/overflow_bar.rs` (new); W6's sentences on the child constraints,
  which said they were unconstrained in width, and on the intrinsics, the baseline and the
  spacing, in design-parity.md; R9's sentence and acceptance list; and the entry "A baseline
  that moves below a relayout boundary leaves its reader where it was" in `docs/gaps.md`.
- **Tests:** `harness_overflow_bar_wraps_to_a_column_when_its_row_does_not_fit`,
  `harness_overflow_bar_intrinsic_heights_decide_by_intrinsic_widths`,
  `harness_overflow_bar_orders_its_column_by_direction`,
  `harness_overflow_bar_mirrors_its_row_in_rtl`,
  `harness_overflow_bar_reports_its_highest_baseline`,
  `harness_overflow_bar_reports_no_baseline_after_a_layout_that_fails`,
  `harness_overflow_bar_relays_out_only_for_a_changed_configuration`,
  `harness_overflow_bar_describes_its_configuration`,
  `an_expanded_child_of_an_overflow_bar_is_refused`,
  `an_overflow_bar_lays_its_row_out_in_the_ambient_direction`,
  `an_overflow_bar_hands_its_settings_to_its_layout`.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC0 **Size:** S

### RC7. Image colour and opacity

- **What:** W7, the ungated half: `color`, `color_blend_mode`, `opacity` on `RenderImage` and
  `Image`. The first step runs the centre-slice case of #27827 and records the result under
  "Validation evidence".
- **Owns:** `crates/flui-objects/src/image/render_image.rs`,
  `crates/flui-widgets/src/image/image.rs`, the image rows of the harness (a new
  `tests/harness/image_paint.rs`).
- **Tests:** `an_image_is_tinted_by_its_colour_and_blend_mode`,
  `an_image_is_faded_by_its_opacity`, `an_image_of_zero_opacity_paints_nothing`,
  `a_tinted_image_keeps_its_transparent_pixels_transparent`,
  `a_fully_transparent_tint_with_src_in_hides_the_image`,
  `harness_image_intrinsics_are_finite_before_the_image_resolves`; the readback samples are
  chosen so the unset property gives a different pixel.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`; the `image` test
  targets of `flui-widgets`.
- **Depends:** RC0 **Size:** S

### RC42. The offset index's edit in the middle — a defect fix in a frozen crate

- **What:** [design.md](design.md), "The offset index". `Virtualizer::splice(at, removed,
  inserted, anchor) -> Result<SplicedAnchor, SpliceOutOfRangeError>` in O(log n) plus the runs
  removed, with the caller's anchor moved with its item and returned with the change of that
  item's offset; `Virtualizer::extent_of(index) -> Option<ItemExtent>`; the module
  documentation of `virtualization.rs` corrected where it says a mid-list insert or delete
  goes through `set_count`. ADR-0003 decided both the edit and the public `ItemExtent`; the
  code and the document disagree with it, which is why the freeze admits the change
  ("Decisions for the owner", 12 and 13). If the owner declines 13, `extent_of` is dropped
  here and RC8 keeps its resident band's answers itself.
- **Frozen-crate files:** `crates/flui-rendering/src/virtualization.rs`, `virtualization/sumtree.rs`.
- **Owns:** those and their tests (`src/virtualization/tests.rs`, and the new
  `tests/virtualizer.rs` with its line in `tests/main.rs`); the other statements of the rule
  the splice changes: `crates/flui-rendering/benches/virtualizer.rs`,
  `crates/flui-rendering/Cargo.toml`'s comments, `crates/flui-rendering/ARCHITECTURE.md`
  ("Lazy-sliver scroll correction"), ADR-0003 (§1's list of the public surface), ADR-0051 (its
  summary and decision 1), the ADR-0051 bullet of `docs/gaps.md`, and this spec's
  `design.md`, `design-parity.md` (W9) and `requirements.md`.
- **Tests:** through the public API in `crates/flui-rendering/tests/virtualizer.rs`:
  `a_splice_keeps_the_extents_on_both_sides`, `a_splice_moves_the_anchor_with_its_item`,
  `a_splice_above_the_anchor_returns_its_correction` (and none for one below it),
  `a_splice_of_a_removed_anchor_lands_on_the_edit`,
  `a_splice_that_moves_no_content_returns_no_correction`,
  `a_splice_correction_is_applied_before_the_next_query`,
  `a_splice_or_a_measure_past_the_end_changes_nothing`,
  `an_insert_into_an_endless_feed_drops_no_measurement`,
  `extent_of_returns_what_set_measured_stored` (100.0 after extents that do not sum exactly);
  beside the tree, which they read: `a_splice_leaves_no_equal_runs_side_by_side`,
  `a_splice_of_an_unbounded_list_keeps_it_endless`,
  `a_splice_past_the_sentinel_truncates_a_deep_tree`,
  `a_join_that_overflows_the_root_grows_the_tree`,
  `a_coalescing_write_borrows_or_merges_its_leaf`,
  `splice_matches_the_item_wise_model` (against `Vec::splice` on an item-wise model); the
  existing virtualization tests and every lazy-list row of the harness unchanged.
- **Checks:** clippy and nextest for `flui-rendering`, `flui-objects`, `flui-widgets`;
  `cargo heli test --doc -p flui-rendering`.
- **Depends:** — **Size:** M

### RC8. Varied-extent list

- **What:** W8 and the walk's half of "The offset index". `walk_virtualizer_band` takes a
  `BandExtents`; `MeasuredExtents` is today's rule and `RenderSliverList` passes it;
  `AuthoredExtents` asks, validates, stores and lays the child out tight at the stored
  extent, each answer charged to the item visible at the asking layout's scroll offset. The
  list keeps `SliverParts` from its first version, with its pinned slots
  announced. `ItemExtentDelegate`, `ItemExtentDimensions`, `EAGER_EXTENT_LIMIT` with its perf
  scenario, `RenderSliverVariedExtentList` with `set_placement`; its `LazyMultiBoxRender`
  block, configuration and alias in a new file of `flui-view`; `SliverVariedExtentList` and
  the `ListView` constructor. `MAX_UNBOUNDED_WINDOW_CHILDREN` stays in `sliver_grid.rs`
  untouched. The mapping decision "A lazy list records only measured extents" is rewritten
  for two extent sources; the dimensions without a scroll offset, the three count cases, the
  eager limit and the rule for each writer of the index (W8) are recorded.
- **Owns:** `crates/flui-objects/src/sliver/item_extent.rs`, `sliver_varied_extent_list.rs`
  (new), `virtualized_band.rs`, the one call of the walk in `sliver_list.rs`; that paragraph
  of `crates/flui-objects/ARCHITECTURE.md`;
  `crates/flui-objects/tests/harness/varied_extent.rs` (new);
  `crates/flui-view/src/element/sliver_varied_extent_list.rs` (new);
  `crates/flui-widgets/src/scroll/sliver_varied_extent_list.rs` (new), `list_view.rs`; the
  perf scenario's file.
- **Tests:** R5's rows as named there
  (`harness_varied_extent_list_places_items_at_the_sum_of_their_extents`,
  `…_gives_a_child_its_extent_whatever_the_child_wants`,
  `…_asks_the_delegate_once_per_item_between_invalidations`,
  `…_asks_at_most_its_budget_in_one_layout`,
  `…_with_fixed_answers_asks_nothing_again_on_a_resize`,
  `…_never_asks_for_an_index_at_or_past_its_count`,
  `…_lays_an_item_out_at_exactly_its_extent`, `…_refuses_a_non_finite_extent`,
  `…_of_zero_extents_builds_a_bounded_window`,
  `…_with_an_endless_source_asks_only_its_window`,
  `…_restores_a_deep_offset_without_walking_from_zero`,
  `…_publishes_its_pinned_child_without_painting_it`,
  `…_keeps_the_visible_items_in_place_when_items_above_are_first_asked`), the shared row,
  `harness_sliver_list_records_each_child_at_its_own_extent`; the existing list,
  grid and fixed-extent rows unchanged; a widget test
  `a_varied_extent_list_view_scrolls_to_an_exact_offset`; the perf scenario held by
  `flui_testing::perf::Baselines`.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view`, `flui-widgets`.
- **Depends:** RC0, RC42, RC43 **Size:** L

### RC9. Tree sliver

- **What:** W9. `TreeRowDelegate` as an immutable snapshot with its length, revision and
  edits, `RosterEdit`, `RosterRevision` typed by `RosterId`, `TreeIndentation`, `TreeReveal`,
  the reveal map, `RenderTreeSliver` on the authored extent source with the indent as
  cross-axis offset and the seven writers of its index as W9 lists them; its block,
  configuration and alias in a new file of `flui-view`; `TreeSliver` with its node source,
  controller and roster, the roster's copy-on-write rows and edit log, a new roster in
  `did_update_view` when the extent rule, the source or the controller changes, rows keyed by
  node id. "Mapping decisions" records the departures from Flutter. Its first step settles
  whether the lazy element re-slots a keyed row whose index moved
  ([design.md](design.md), "Unverified"). The tree is the first caller of `splice` and reads
  no correction from it: it shares the varied-extent list's `AnswerSettlement`, which returns
  the move of the row the layout's scroll offset names, measured on the rows as laid out, the
  rule of [ADR-0417](../../../adr/ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md),
  which supersedes ADR-0051 decision 1: its structural-edit clause, and its accumulator for a
  sliver whose rows its offset index does not place. The viewports keep a pass's corrections
  on every exit, which ADR-0054 decision 2 states. `docs/gaps.md` holds the five records of
  `flui-rendering` the supersession leaves stale.
- **Owns:** `crates/flui-objects/src/sliver/sliver_tree/` (new), `answer_settlement.rs` and
  `viewport/` beside it for the correction, those entries of `docs/gaps.md`,
  ADR-0417, the `Superseded-by:` line of ADR-0051 and decision 2 of ADR-0054,
  `crates/flui-objects/tests/harness/tree_sliver.rs` (new),
  `crates/flui-view/src/element/sliver_tree.rs` (new),
  `crates/flui-widgets/src/scroll/tree_sliver/` (new) and its test module; what the walk needs
  in `virtualized_band.rs` to map the window through the reveal map and to place a child at a
  cross-axis offset.
- **Tests:** R6's harness rows and widget tests, as named there, and the shared row.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view`, `flui-widgets`.
- **Depends:** RC8, RC43, RC42; not at the same time as RC38 **Size:** L

### RC10. Pinned and resizing child-sized headers

- **What:** W10, `RenderPinnedHeaderSliver`, `RenderSliverResizingHeader`, `HeaderFrame` as
  an inherited value the header's layout wakes its widget to rebuild when it changes,
  widgets `PinnedHeaderSliver` and `SliverResizingHeader`; the check of the prototype flags
  against the children. The group rows of R7, over the new headers and the existing pinned
  one; a failing row is fixed in the group.
- **Owns:** `crates/flui-objects/src/sliver/child_sized_header.rs` (new),
  `crates/flui-objects/tests/harness/child_sized_header.rs` (new),
  `crates/flui-widgets/src/scroll/pinned_header_sliver.rs`, `sliver_resizing_header.rs`,
  `header_frame.rs` (new) and their test modules;
  `crates/flui-objects/src/sliver/sliver_main_axis_group.rs` and `sliver_cross_axis_group.rs`
  only if a group row fails.
- **Tests:** R7's rows and widget tests, as named there, except those RC11 names; the
  shared row. The child-sized case of `a_pinned_header_keeps_a_following_clip_at_its_edge` is
  in RC3's table.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC43 **Size:** M

### RC11. Floating child-sized header

- **What:** W10, `RenderSliverFloatingHeader` and `SliverFloatingHeader`. The floating state
  machine moves out of `RenderSliverFloatingExtentHeader` into a private type in a file of its
  own, owned by both header families; public names do not change.
- **Owns:** `crates/flui-objects/src/sliver/sliver_persistent_header.rs`, a new
  `floating_header_state.rs` beside it, `child_sized_header.rs` (after RC10),
  `crates/flui-widgets/src/scroll/sliver_floating_header.rs` (new) and its test module.
- **Tests:** `harness_floating_header_returns_by_the_distance_scrolled_back`,
  `harness_floating_header_returns_under_a_preceding_pinned_sliver` (both scroll directions,
  four axis directions), `harness_floating_header_snaps_open_when_released_past_half`; widget
  test `a_floating_header_returns_on_a_scroll_of_its_nested_body`; the rows of
  `family_persistent_header` unchanged.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC10 **Size:** M

### RC12. Sliver layout builder and fractional padding

- **What:** W11. `SliverConstraintsCell`, `SliverLayoutDimensions`,
  `RenderSliverLayoutBuilder`, the sliver twin of the layout-builder element,
  `SliverLayoutBuilder` with its two constructors; `RenderSliverFractionalPadding`,
  `SliverFractionalPadding`, `PageView::pad_ends` and the page arithmetic at the ends.
- **Owns:** `crates/flui-objects/src/sliver/sliver_layout_builder.rs`,
  `sliver_fractional_padding.rs` (new), a new cell file beside
  `crates/flui-objects/src/layout/layout_constraints_cell.rs`, a new element file beside
  `crates/flui-view/src/element/layout_builder.rs`,
  `crates/flui-widgets/src/scroll/sliver_layout_builder.rs`, `sliver_fractional_padding.rs`
  (new), `page_view.rs`, `crates/flui-objects/tests/harness/sliver_layout_builder.rs` (new).
- **Tests:** `a_sliver_layout_builder_rebuilds_only_when_its_dimensions_change`,
  `a_sliver_layout_builder_of_constraints_rebuilds_on_a_scroll`,
  `a_sliver_layout_builder_adopts_its_child_geometry`,
  `a_rebuild_requested_during_layout_is_delivered_and_the_next_one_too` (one table over both
  builders), `a_padded_page_view_centres_its_first_and_last_page`,
  `an_unpadded_page_view_leaves_no_blank_space`, `an_unpadded_page_view_reaches_its_last_page`,
  `a_page_overlapping_the_viewport_edge_is_hit_where_it_is_painted`;
  `harness_sliver_fractional_padding_pads_by_the_viewport_fraction`,
  `harness_sliver_constraints_report_the_logical_scroll_direction`,
  `harness_sliver_layout_builder_passes_its_dimensions_to_its_cell`.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view`, `flui-widgets`.
- **Depends:** RC2 **Size:** M

### RC13. Records for what stays covered by a different design

- **What:** W18. Six entries in "Mapping decisions" of `crates/flui-objects/ARCHITECTURE.md`,
  from the table "Covered by a different design" of [design.md](design.md), each citing the
  tests that hold the FLUI form. For the nested-scroll entry: each of R18's six behaviours gets
  its ADR-0209 section and a test by name, a new test where the behaviour holds and none names
  it, or an entry in `docs/gaps.md`.
- **Owns:** those six paragraphs; new cases in the nested-scroll test module of
  `crates/flui-widgets/tests/`; the gap entries it adds.
- **Tests:** the ones it adds; every test it cites is found by `rg` under its name.
- **Checks:** the `checks` job's document steps; nextest for `flui-widgets` if a test is added.
- **Depends:** — **Size:** S

### RC14. ADR: tap classification

- **What:** the ADR of W12, in the shape of `docs/adr/README.md`, with the options of
  [design.md](design.md). It records what W12 holds fixed and answers W12's eight scenarios,
  each with the type or the named test that rules the failure out: a class for every action;
  an activation that regions hear and none stops, and the order under a panic; the doors
  tests use; liveness from the frame on screen; the record from the unpruned hit path and the
  terminal event for every end of a contact; a field's overlays in its group; configuration
  read at delivery; a down that stops a fling. It also decides which of a barrier and a region
  dismisses a popup route. It names ADR-0208 §2 rule 4 (who admits a
  hold) as the section its acceptance supersedes, and states the ownership row "consuming
  region, outside contact" itself. ADR-0208 is edited only at acceptance. Its first step settles the W12 points of
  [design.md](design.md), "Unverified", by reading
  `crates/flui-interaction/src/gesture/arena/` and the binding's teardown paths.
- **On acceptance** (2026-12-09): the owner accepted the record and granted decision 21 of
  [design.md](design.md); the other five points of its "Open questions" stay open. ADR-0424
  carries `Supersedes:` and ADR-0208 `Superseded-by:` for §2 rule 4 only, and keeps its text.
  `docs/gaps.md` has one bullet per unbuilt section of the ADR, the ownership row among them;
  RC15 and RC32 remove them. ADR-0424 also supersedes, and ADR-0020 names it for, the one sentence of its §6
  that gives every `ModalRoute` a barrier. ADR-0330 §2's "the barrier" is rewritten as the
  route's pointer dismissal, in the change that builds the route's second form (RC15).
- **Owns:** one new file in `docs/adr/`; the header line of
  `docs/adr/ADR-0208-gesture-ownership-table-and-composition.md`; its bullets in
  `docs/gaps.md`.
- **Checks:** the `checks` job's document steps, the ADR-number step; a design read.
- **Depends:** — **Size:** M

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

### RC32. Tap regions, accessibility activations

- **What:** W12's activation route as RC14 decides it (ADR-0424 §6 and §7). Not gated; it
  waits on RC15.
  - The class of every `SemanticsAction`, `SemanticsAction::is_activation`, beside the enum
    in `flui-protocol`: `Click` and `ShowContextMenu`. The protocol gains no other value.
  - The render object a resolved `SemanticsActionInvocation` carries (the one that formed a
    boundary node, the host of a region node, none for an unbound node).
  - The door is `PresentationState::dispatch_semantics_action`: the closing check, the
    resolve, the regions told (`TapRegionRegistry::tell_activation`, from the two-way
    ancestry walk with the scopes on it: `Down`, `Up` and `Tap` with `TapOrigin::Semantics`),
    the closing check again, the handler. No region stops an activation.
    `SemanticsActionInvocation::invoke` joins `disallowed-methods` with its one `#[expect]`,
    in that function. The rustdoc of `AgentError::HandlerPanicked` names a region's callback
    beside the handler.
  - `flui_testing::a11y::invoke_semantics_action` decodes and calls the presentation's door
    through `UiRuntime::dispatch_semantics_action_for_test`, behind the `testing` feature;
    its three callers in `flui-testing` follow. The activation tests run through
    `Tester::try_semantics_action`, which reaches the dispatch through the window's agent.
  - The hand form goes: the sites of `crates/flui-widgets/tests/catalog_disclosure.rs`,
    `catalog_slider.rs`, `scroll.rs` and `semantics.rs` that resolve with
    `PipelineOwner::resolve_semantics_action` and invoke by hand move to
    `Tester::semantics_action`. A site that cannot move gets an entry in `docs/gaps.md`,
    written by this task.
- **Owns:** `tell_activation` in `crates/flui-interaction/src/pointer/tap_region.rs`; the
  invocation's render object in `crates/flui-semantics/src/owner.rs`;
  `crates/flui-runtime/src/presentation/accessibility.rs`, the testing accessor beside
  `presentation_closing_for_test` in `crates/flui-runtime/src/ui_runtime/presentations.rs`
  and the rustdoc in `crates/flui-runtime/src/ui_runtime/agent.rs`; the class in
  `crates/flui-protocol/src/semantics.rs`; `crates/flui-testing/src/a11y.rs` and its callers
  in `widgets.rs`, `widgets/harness.rs` and `gesture_alternatives.rs`; those four test files
  of `flui-widgets`; the sentence of `crates/flui-widgets/ARCHITECTURE.md` that names
  `PipelineOwner::resolve_semantics_action` as the route; the entry in `clippy.toml`; new
  cases in the tap-region test module of `flui-widgets` and in `flui-runtime`'s tests; its
  bullets in `docs/gaps.md`.
- **Tests:** `a_screen_reader_activation_is_classified_by_ancestry`,
  `an_activation_of_a_merged_node_above_a_region_is_inside_it`,
  `a_screen_reader_activation_is_classified_once`,
  `a_region_that_acts_on_down_closes_on_an_activation`,
  `an_activation_outside_a_consuming_region_still_runs_its_action`,
  `a_panicking_region_callback_still_runs_the_handler`,
  `a_presentation_closed_by_a_region_callback_runs_no_handler`,
  `the_dismiss_node_of_a_route_dismissed_outside_pops_it_once`,
  `the_kit_door_tells_regions_as_the_runtime_door_does`,
  `every_semantics_action_has_a_tap_class` (the two lists over `SemanticsAction::ALL`),
  `an_action_that_is_no_activation_reaches_no_region_and_runs`, the activation rows of
  `a_press_on_an_embedded_view_is_inside_the_region_around_it` and
  `two_contacts_outside_a_region_end_with_their_own_ids`. A search for a resolved
  invocation invoked by hand finds the door in production code and, in `tests/`
  directories, only `flui-semantics`.
- **Checks:** clippy and nextest for `flui-protocol`, `flui-semantics`, `flui-interaction`,
  `flui-runtime`, `flui-testing`, `flui-widgets`; workspace clippy once, for the new
  disallowed method.
- **Owed on devices:** a screen reader's click outside a focused field (VoiceOver, TalkBack,
  Narrator), as rows of `platform-parity.toml`.
- **Depends:** RC15 **Size:** M

### RC16. ADR: filters and group blend as paint effects

- **What:** the ADR of W13 and W26: field or scope; the order, recommended as the group
  composite (alpha and blend mode as one step, on `PaintOpacity`), the clip, the filter, the
  transform; a filter as a function of the size; bounds and rounding; the group layer for
  blend and mask, with its measured cost; what a filter over a native view does until W17
  decides. Its first step checks the prior art the order cites. Written when RC17 may start.
- **Owns:** one new file in `docs/adr/`; on acceptance its bullets in `docs/gaps.md`, which
  RC17, RC18 and RC40 remove. **Depends:** — **Size:** M

### RC17. Subtree filters — gated

- **What:** W13 as RC16 decides it; closes the gap "No widget filters its subtree's colours or
  pixels". The records that state the effect order are rewritten for four effects.
- **Frozen-crate files:** `crates/flui-rendering/src/traits/paint_effects.rs` (the field and
  the documentation of the nesting order) and the place effects are lowered to the scene (or
  `context/paint.rs` if RC16 chooses scopes); the sentences of
  `crates/flui-rendering/ARCHITECTURE.md` that state the order ("opacity, clip, transform, in
  that fixed nesting order") and the `ImageFiltered` row of "Deferred producers"; readback
  rows in `flui-engine`'s tests.
- **Owns:** those, `crates/flui-objects/src/proxy/color_filtered.rs`, `image_filtered.rs`
  (new), `crates/flui-objects/tests/harness/filters.rs` (new),
  `crates/flui-widgets/src/paint/color_filtered.rs`, `image_filtered.rs` (new), the gap entry.
- **Tests:** a readback row per filter kind, `a_filtered_subtree_is_hit_where_it_is_laid_out`,
  `a_filtered_subtree_at_an_offset_paints_at_that_offset`,
  `a_blurred_subtree_at_a_fractional_scroll_offset_repaints_without_an_edge`,
  `a_disabled_image_filter_pushes_no_layer`,
  `a_filter_change_does_not_repaint_the_child` and
  `a_node_with_a_clip_and_a_filter_cuts_the_filters_output` (if RC16 chooses the effect
  field). `rg 'opacity, clip, transform'` across `crates/` and `docs/` finds no sentence
  that gives three effects as the whole order.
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
- **Depends:** RC26. The third part is a defect fix and may land alone before the freeze lifts.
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

### RC33. Anchored placement

- **What:** W23. `AnchoredPlacement`, `PlacementSide`, `NoFit`, `Placed`, `PlacementMemory`,
  `PlacementArea::of`, the one layout delegate over them. The popup menu's and the selection
  toolbar's own delegates are deleted; the popup menu configures the delegate with
  `NoFit::Overlap` and the selection toolbar with its over-and-under order, each holding a
  `PlacementMemory` in its state.
- **Owns:** `crates/flui-widgets/src/overlay/placement.rs` (new) and
  `crates/flui-widgets/tests/anchored_placement.rs` (new); the
  placement code of `crates/flui-widgets/src/popup_menu.rs` and
  `crates/flui-widgets/src/text/selection_menu/toolbar.rs`.
- **Tests:** `a_placement_takes_its_preferred_side_when_it_fits`,
  `a_placement_falls_back_in_order`, `a_placement_shifts_to_stay_inside`,
  `a_placement_does_not_flip_back_and_forth_at_the_threshold`,
  `a_placement_keeps_its_side_across_a_rebuild`, `a_placement_mirrors_in_rtl`,
  `a_placement_of_a_child_larger_than_the_area_is_finite`,
  `a_placement_that_shrinks_fits_on_its_roomiest_side`,
  `a_placement_that_overlaps_reports_that_it_covers_its_anchor`,
  `a_placement_stays_above_the_keyboard`; through the widgets,
  `the_menu_keeps_clear_of_the_safe_area_and_overlaps_on_the_roomier_side`,
  `the_menu_keeps_its_side_until_its_preferred_side_has_room_to_spare`,
  `the_menu_keeps_its_side_across_the_rebuilds_a_keyboard_causes`,
  `the_toolbar_centres_over_the_selection_and_keeps_clear_of_the_safe_area` and
  `the_toolbar_goes_back_over_the_selection_once_it_has_room_to_spare`; the popup menu's and
  the selection toolbar's earlier placement tests unchanged. A search for the menu's old delegate finds nothing in the repository,
  and `rg 'ToolbarLayout' crates/` finds nothing; `packages/flui-cupertino/src/
  navigation_toolbar.rs` keeps its own type of that name, which is another concept.
- **Checks:** clippy and nextest for `flui-widgets`; clippy and nextest for
  `packages/flui-material` and `packages/flui-cupertino` (users of the menu and the toolbar).
- **Depends:** — **Size:** M

### RC34. First that fits

- **What:** W24. `RenderFirstThatFits`, `FitAxes`, `FirstThatFits`: each alternative laid out
  once per pass, the probe's size the shown size, the last alternative never probed. The
  pipeline accepts a mounted child that a layout skips
  ([design-beyond.md](design-beyond.md#w24-first-that-fits), "Alternatives after the choice").
- **Owns:** `crates/flui-objects/src/layout/first_that_fits.rs` (new),
  `crates/flui-objects/tests/harness/first_that_fits.rs` (new),
  `crates/flui-widgets/src/layout/first_that_fits.rs` (new) and its test module.
- **Tests:** `harness_first_that_fits_shows_the_first_alternative_that_fits`,
  `harness_first_that_fits_lays_each_alternative_out_once_per_pass`,
  `harness_first_that_fits_falls_back_to_its_last_alternative`,
  `harness_first_that_fits_hides_the_others_from_hits_and_semantics`,
  `harness_first_that_fits_on_one_axis_ignores_the_other`,
  `harness_first_that_fits_dry_layout_makes_the_same_choice`; widget test
  `a_layout_builder_in_an_alternative_builds_once_per_pass_and_settles`; the shared row.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC43 **Size:** S

### RC35. A wrap that stops

- **What:** W22. `layout/leading_run.rs`; `RenderToolbarItems` calls it; `RenderWrap` gains
  `max_runs`, the indicator, the reserve with its key (stated in
  `crates/flui-objects/ARCHITECTURE.md`, "A wrap stops after a number of runs") and
  `WrapSplit` with its wake; `Wrap` gains its two builder methods and, with an indicator, a
  state that installs the wake and rebuilds the indicator when the count changed
  ([design.md](design.md), "A value a frame decided reaches a widget on a change"). The two
  records
  that say a wrap cannot hide what does not fit are rewritten: the module documentation of
  `toolbar_items.rs` and the mapping decision "A toolbar row hides…".
- **Owns:** `crates/flui-objects/src/layout/leading_run.rs` (new), `wrap.rs` (after RC1),
  `toolbar_items.rs`; that paragraph of `crates/flui-objects/ARCHITECTURE.md`;
  `crates/flui-objects/tests/harness/wrap_overflow.rs` (new);
  `crates/flui-widgets/src/wrap/` and its test module.
- **Tests:** R22's rows and widget tests, as named there; the shared row; the rows of
  `RenderToolbarItems` unchanged. `rg 'cannot hide'` and `rg 'RenderWrap'` over the two
  records find no sentence that says a wrap cannot hide a child.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC43 **Size:** M

### RC36. Tracks

- **What:** W21, the replacement: `layout/tracks.rs` with `TrackSize` and `resolve`.
  `TableColumnWidth` is deleted and every user moves to `TrackSize`; `RenderTable` calls
  `resolve`. No behaviour change. The pull request says why `flui-sdk`'s surface test
  changes: it pins a re-export by name, and the name is the thing replaced.
- **Owns:** `crates/flui-objects/src/layout/tracks.rs` (new), `table_column.rs` (deleted),
  `table.rs`; the table's lines of `crates/flui-objects/tests/render_object_harness.rs` (its
  import and its rows' uses of the type); `crates/flui-widgets/src/layout/table.rs` and
  `crates/flui-widgets/tests/table.rs`; the re-export in `crates/flui-sdk/src/lib.rs` and the
  two lines of `crates/flui-sdk/tests/surface.rs`; `packages/flui-material/src/data_table.rs`
  and `packages/flui-material/tests/data_table.rs`; each document that names the old type;
  the two unreleased fragments that name it, `changelog.d/widgets-one-path.md` and
  `changelog.d/claude-project-thread-wzs1nq.md`, corrected to the new name if they have not
  been released; its own fragment, which names the rename.
- **Tests:** the rows of `RenderTable`, the `Table` widget tests, `flui-sdk`'s surface test and
  the data table's tests green under the new name; the mutation run over `resolve` is caught
  by them, or the task adds the row that catches it. `rg 'TableColumnWidth'` across `crates/`,
  `packages/`, `docs/`, `changelog.d/` and each `ARCHITECTURE.md` finds it only in this spec,
  in the task's own fragment, in the "formerly" note of `changelog.d/widgets-one-path.md` and
  in released entries of `CHANGELOG.md`.
- **Checks:** clippy and nextest for `flui-objects`, `flui-widgets`, `flui-sdk`,
  `packages/flui-material`, and the facade's own tests.
- **Depends:** — **Size:** M

### RC41. Grid

- **What:** W21. `RenderGrid`, `GridParentData`, `Grid`, `GridCell`. `GridParentData` is defined in
  `flui-objects`, beside the grid.
- **Owns:** `crates/flui-objects/src/layout/grid.rs` (new),
  `crates/flui-objects/tests/harness/grid.rs` (new),
  `crates/flui-widgets/src/layout/grid.rs` (new) and its test module.
- **Tests:** R21's nine rows, as named there.
- **Checks:** clippy and nextest for `flui-objects` and `flui-widgets`.
- **Depends:** RC36, RC1, RC0 **Size:** L

### RC37. The geometry observer

- **What:** W19's ungated half. `GeometryObserver` and `ObservedGeometry`: a private leader
  around the child, a `LeaderWatch` taken in `create_state`, a listener that holds a `Weak`
  to the state's cell and delivers through `commit`. Its first step measures a few hundred
  observers in a list against the perf baselines ([design.md](design.md), "Unverified").
- **Owns:** `crates/flui-widgets/src/observe/` (new) and its test module.
- **Tests:** R19's tests, as named there, except those RC44 names.
- **Checks:** clippy and nextest for `flui-widgets`.
- **Depends:** — **Size:** S

### RC44. The visibility observer — gated

- **What:** W19's gated half. `LeaderGeometry` gains the leader chain's transform and its
  resolved clip, read from the applied `SceneVersion`, so a watch reports a change of either;
  `VisibilityObserver` and `ObservedVisibility` with thresholds and a margin. The record
  "A follower's build hears its leader's geometry after paint" of
  `crates/flui-rendering/ARCHITECTURE.md` is rewritten: what a watch reports, and why a
  watch and not a post-frame check, in terms that hold since ADR-0367. No ADR: the fields
  are additive on a `#[non_exhaustive]` struct and change no decision. Its first step shows
  that the clip a leader's chain resolves equals the clip `presented_placement` reports for
  the same node.
- **Frozen-crate files:** `crates/flui-rendering/src/pipeline/owner/leader_watch.rs`, that
  paragraph of `crates/flui-rendering/ARCHITECTURE.md`; the read in
  `crates/flui-layer/src/scene/version.rs`.
- **Owns:** those and `crates/flui-widgets/src/observe/visibility.rs` (new, after RC37) with
  its tests.
- **Tests:** in `flui-rendering`'s tests
  `a_leader_watch_reports_a_change_of_its_clip_and_transform` and the existing leader-watch
  tests unchanged; widget tests
  `a_visibility_observer_reports_the_fraction_a_viewport_leaves`,
  `a_visibility_observer_reports_only_when_a_threshold_is_crossed`,
  `a_visibility_observer_with_a_margin_reports_before_its_subtree_shows`,
  `a_visibility_observer_reports_zero_for_an_offstage_subtree`,
  `a_visibility_observer_under_a_rotation_reports_its_bounding_fraction`; the selection
  handles' suites unchanged.
- **Checks:** clippy and nextest for `flui-layer`, `flui-rendering`, `flui-widgets`,
  `flui-sdk` (the plugin hook that listens to a watch).
- **Depends:** RC37 **Size:** M

### RC38. Sticky rows

- **What:** W20. `StickyRows`, `sliver/sticky_rows.rs`, the mode on `RenderSliverList` and
  `RenderSliverVariedExtentList`, `.sticky_rows(..)` on their widgets and on `ListView`.
  `LazyMultiBoxRender::kept_outside_band`. The lazy element's manager forms one kept set
  per service pass before the reconcile, from the held children and that index, resolved to
  resident elements; its reconcile and its build admission read it, and its eviction reads its
  kept index and resolves the holds again after the reconcile. The function that builds a lazy
  sliver's pass in one order and commits once (`sliver/band_parts.rs`) is built here with its
  band, pinned and sticky steps: the pinned step leaves out the index the sticky rule takes, a
  stuck header inside the band is laid out by the walk and only moved and shown by the sticky
  step, and one outside the band is laid out by the sticky step.
- **Owns:** `crates/flui-objects/src/sliver/sticky_rows.rs`, `band_parts.rs` (new),
  `sliver_list.rs`, `sliver_varied_extent_list.rs` (after RC8), `virtualized_band.rs`;
  `crates/flui-objects/tests/harness/sticky_rows.rs` (new);
  `crates/flui-view/src/element/sliver_adaptor.rs` (the trait method, the manager's kept
  set and admission, `ListConfig`), `sparse_children.rs` (the reconcile and `retain_band`),
  `sliver_varied_extent_list.rs` (its configuration, after RC8); the paragraph of
  `crates/flui-view/ARCHITECTURE.md` on what the lazy element keeps built;
  `crates/flui-widgets/src/scroll/sliver_list.rs`, `sliver_varied_extent_list.rs`,
  `list_view.rs`.
- **Tests:** R20's rows and widget tests, as named there; the lazy-list and pinned-child
  suites of `flui-view` and `flui-widgets` unchanged.
- **Checks:** clippy and nextest for `flui-objects`, `flui-view` and `flui-widgets`.
- **Depends:** RC8, RC43; not at the same time as RC9 (`virtualized_band.rs`) or RC24
  (`sliver_adaptor.rs`) **Size:** L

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

- **What:** W26 as RC16 decides it: the group layer, its lowering, the blend mode on
  `PaintOpacity`, `RenderBlendGroup`, `RenderMask`, `BlendGroup`, `Mask`. The records that
  state the composite are rewritten.
- **Frozen-crate files:** a new layer file in `crates/flui-layer/src/` and its registration;
  the lowering in `flui-engine`'s layer renderer; `crates/flui-rendering/src/traits/
  paint_effects.rs` and where effects are lowered to the scene; the "`blend` on
  `PaintOpacity`" row of "Deferred producers" in `crates/flui-rendering/ARCHITECTURE.md`.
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

Empty until a task lands. Each task records here the final names of its tests, the commands it
ran with their results, and the pull request.

### RC0

`cargo test --locked -p flui-objects --test render_object_harness`: 37 passed.
`cargo test --locked --release -p flui-objects --test render_object_harness catalog`: 1 passed.
`cargo clippy --locked -p flui-objects --all-targets -- -D warnings` and `cargo fmt --all --check`:
clean. The guard's tests are listed in design-parity.md W1; each was seen failing with its fix
taken out by hand. The mutation run and typos were not run on the branch. Pull request: #3185.

### RC1

`cargo test --locked -p flui-objects`: 10 unit, 40 harness, 19 and 2 doc tests passed.
`cargo test --locked --no-fail-fast -p flui-widgets -p flui-testing` and
`cargo test --locked -p flui-rendering`: passed. `cargo clippy --locked -p flui-objects -p
flui-widgets -p flui-testing -p flui-rendering --all-targets -- -D warnings` and
`cargo fmt --all --check`: clean. The shown family's rows are listed under RC1's Tests; each fix
was seen failing with it taken out by hand. The mutation run and typos were not run on the
branch. Pull request: #3186.

### RC2

`cargo test --locked -p flui-objects`: 10 unit, 41 harness, 19 and 2 doc tests passed.
`cargo clippy --locked -p flui-objects --all-targets -- -D warnings` and `cargo fmt --all
--check`: clean. The three rows of `family_sliver_pass_through` pass over the seven objects as
`main` has them too. cargo-gamma was not available, so each line of the two rules and each
changed call site was mutated by hand, one at a time, and the harness run. Caught: the
childless geometry and the cross axis's childless claim by
`harness_a_childless_sliver_proxy_has_zero_geometry`; the ignore-pointer and anchor layouts,
the onstage offstage geometry and the hit tests of the ignore pointer, both opacities and the
anchor by `harness_a_sliver_proxy_reports_its_child_geometry_and_passes_hits_to_it`; a layout
rule that drops a correction and a hidden offstage that forwards its child's geometry by
`harness_a_sliver_proxy_forwards_its_child_correction_unless_hidden`; the rest by existing rows
of the semantics, sliver-wrapper and sliver-list families. Two mutants survive, each
equivalent. The layout rule without its childless branch lays out child 0 of a childless node,
and both sliver layout contexts answer a missing child with `SliverGeometry::ZERO` themselves
(`DriverSliverLayoutContext::layout_child` and the direct storage of
`RawSliverLayoutContext::layout_child` in `flui-rendering/src/protocol/sliver_protocol.rs`).
The cross axis without `|| geometry.scroll_offset_correction.is_some()` puts its claim on a
correcting geometry and positions its child at the zero offset it already has; no consumer
reads a correcting geometry past its correction (the viewport returns it at once in
`sliver/viewport/core.rs` and caches no correcting geometry, the cross-axis group returns it,
the main-axis group and the padding answer a fresh correction), and the next pass lays the
sliver out again, so no row can see the guard; the correction row holds that the correction
reaches the viewport. Typos was not run.

### RC43

These ran on the branch merged with `main` at `6960e795`. `cargo test --locked -p flui-objects`:
14 unit, 50 harness (1 ignored), 19 and 2 doc tests passed. `cargo test --locked --no-fail-fast
-p flui-rendering`: 45 unit, the compile-fail case, 5 perf, 130 `rendering_it` (1 ignored, among
them `seam_records::what_a_layout_computed_is_in_the_layout_record`), the allocation targets and
88 and 17 doc tests passed. `cargo clippy --locked --all-targets -- -D warnings` for
`flui-objects` and for `flui-rendering`, one crate at a time, and `cargo fmt --all --check`:
clean. `flui-view` (39 unit, 108, 24 with 53 ignored, 16, 5 and 1) and `flui-widgets` (35 unit,
206 `widgets_it`, 22 perf, the image, nested-scroll and routable targets and the doc tests)
passed at the earlier merge with `main` at `4a59a09` and were not run again here; their perf
targets were (below). Heli and nextest were not installed, so plain cargo ran. `rg
'is_pinned_slot|clear_slots|attached_child_count' crates/ docs/adr/` finds nothing. The layout
fact `attached_child_count` of the list, the fixed-extent list and the grid became `shown`,
written by `inspect_layout` as `main` asks of a layout's outputs; the rows of `LAYOUT_FACTS` in
`tests/harness/configuration.rs` read it at the counts the record shows (11 for the
fixed-extent list and 6 for the grid, where every attached child was counted before), and
`flui-rendering`'s layout-record row (`seam_records.rs`), its inspection helper
(`src/testing/inspect.rs`) and `docs/TESTING.md` name `shown`.

The perf targets ran as CI runs them, `FLUI_PERF_BASELINE=check CARGO_PROFILE_DEV_OPT_LEVEL=0
cargo test --locked --workspace --exclude flui-native --features
flui/material,flui/cupertino,flui/native,flui/serde --test perf` (the workspace's features
unify, which moves the application's counts), at this head against the baseline files of
`main` at `6960e795` (`main` at `496b0ab3` holds the same files): `flui`, `flui-cupertino`,
`flui-material`, `flui-rendering`, `flui-view` and `flui-widgets` passed, and no count rose.
`app_start` equals its baseline (1486173 bytes, 5441 allocations, 257 reallocations, 518
elements, 243 render objects). `list_10k_scroll_one_screen` counts 561088 bytes, 1233
allocations and 147 reallocations, under its baseline (565696, 1235, 148), and its other counts
equal it. 26 of the 58 records fall under their files and none rises; the falls include
scenarios that mount no lazy sliver (`checkbox_alone`, `not_shown_retry`), and `main` was not
run here, so they are not credited to this change. The record first kept one 48-byte part per shown child in a `Vec`,
which grew on the frame a band outgrew it: `list_10k_scroll_one_screen` rose to 592168 bytes,
1505 allocations and 159 reallocations (baseline 586024, 1504, 158). Kept in a one-part
`SmallVec` with a `Vec` of announced slots, it made each lazy sliver's render object 72 bytes
larger than the count and the pinned slots it replaced, and `app_start`, which mounts one list,
rose to 1509373 bytes (baseline 1509301). Now its first part lives inline as a `u32` range while
it draws its slots whole, the other parts and the announced slots spill into a boxed block the
record keeps, and the record is 32 bytes (a const assertion holds it); `-p flui` alone counts
`app_start` 72 bytes lower than before the change (1509165 to 1509093).

A lazy sliver whose own layout panics is poisoned until it or a descendant is marked as needing
layout. In the frame of the panic the walk hands the viewport a zero stand-in, clears the
sliver's need for layout and paints it, so the empty record draws nothing. A later pass that
skips the poisoned sliver serves the viewport the geometry the sliver last committed, and the
empty record leaves a blank band of that extent, the slivers after it in their places. The
record keeps no earlier pass for that band, since the failed pass may have moved the children it
laid out; R2 states the error and the panic apart, and the failed-layout row reads the frame of
the panic and a later pass.

A pass in which a child's layout fails and is handed a stand-in still commits, and the sliver is
hit and published before it is painted again: the layout context cannot tell that pass from one
that serves a poisoned child its stand-in, so the fix waits on `flui-rendering`
([gaps](../../../gaps.md#a-lazy-sliver-whose-childs-layout-fails-is-hit-and-published-before-it-is-painted)).

The rows, in `tests/harness/shown.rs` and the `family_shown` table: the shared row
`harness_<object>_hits_and_publishes_a_child_only_where_it_paints` for `sliver_list`,
`sliver_fixed_extent_list`, `sliver_grid` and `sliver_carousel`, alone and under a scrollable,
over the `Keeper` trait the seven overflow boxes now run it through too;
`harness_a_sliver_part_is_hit_where_it_is_painted` (the carousel's masked item, four axis
directions, both growth directions, and the clip's edges, half-open in paint coordinates);
`harness_a_carousel_paints_its_largest_mask_last` (six
items at rest, where slot order would paint the largest mask first); `harness_a_lazy_sliver_shows_nothing_after_a_layout_that_fails`
(a returned error for each of the four slivers, and a panic for the grid, which then draws no
child, and a later pass that a sibling sliver asks for, which keeps the grid's band blank and
the sibling where the good layout put it); `harness_a_lazy_sliver_keeps_showing_past_a_poisoned_child` (a child whose layout
panics, and the next pass, which serves it its stand-in and shows the others);
`harness_a_carousel_item_with_an_empty_mask_is_not_shown` (a centred hero layout in 140 px with
24 px spacing, whose large keyline has no room);
`harness_overlapping_parts_are_hit_in_reverse_paint_order` (two overlapping grid tiles attached
in both orders, and a list and a fixed-extent list attached out of order);
`harness_<sliver>_publishes_its_pinned_child_without_painting_it` for the four slivers;
`harness_a_pinned_child_under_the_point_is_not_hit` (a list's pinned row grown across the window
after the band left it, under a point no shown row takes); and the
keeper guard `every_keeper_of_a_shown_record_runs_the_shared_row` with `SliverParts` among its
record types. `harness_a_part_with_a_non_finite_clip_is_not_shown`,
`a_geometry_the_walk_refuses_leaves_the_record_empty`,
`consecutive_slots_shown_whole_are_one_part` and `a_band_shown_in_slot_order_asks_the_heap_for_nothing`
are unit tests of `src/shown.rs`: no keeper's
public API builds a non-finite clip or a geometry the walk refuses, and none shows how many
parts the record keeps, so the refusal, the commit gate and the runs are read on the record. ADR-0265's `harness_lazy_slivers_keep_a_pinned_child_out_of_band`
and every other lazy-list row are unchanged and pass.

One expectation is reversed: `harness_render_sliver_grid_hit_test_keeps_pre_panic_band_after_a_poisoned_relayout`
held that a grid whose delegate panics mid-layout still hits the tiles of its last good layout.
R2 asks the opposite (no child is hit or published until a layout succeeds), so the row is
removed and the failed-layout row asserts the reverse with the same delegate (`NoColumns`).
With `src/` at the base commit and these tests, the failed-layout row fails (the list hits
`target` after a refused layout), as do the pinned rows of the list, the fixed-extent list and
the grid (their semantics visit admitted an unpinned child the band left); the shared row, the
hit-where-painted row and the overlapping row pass there, since they pin behaviour this task
keeps. A refused layout ends the frame before semantics, so the published tree stays the last
frame's, as the picture does; the row reads the record's semantics visit there, and the
published tree after the frame that contains the grid's panic.

cargo-gamma was not available, so each changed line of the record and of the readers was
mutated by hand, one at a time, and the rows run. Caught: the hit walk run forward and the
grid's or the fixed-extent list's `order_by_slot` dropped by the overlapping row; the clip test
of a hit dropped and the carousel's reported clip held `None` by the carousel's shared row and
the hit-where-painted row; the reversed main axis not inverted, or inverted from a zero paint
extent, by the hit-where-painted row; the axis swapped by those two and the failed-layout row;
the commit gate held open by `a_geometry_the_walk_refuses_leaves_the_record_empty`; the finite
check dropped and `begin` keeping the last pass's parts by
`harness_a_part_with_a_non_finite_clip_is_not_shown`; the list's semantics visit held `true` by
the failed-layout row and the list's pinned row; the list's or the grid's pinned slots shown
instead of announced, or not announced, by their pinned rows and ADR-0265's row. Two survive,
each equivalent. `begin` without `self.frame = None`: `begin` takes the parts, so a stale frame
gates no part and the hit test answers `false` either way. The carousel's semantics clip held
`None`: a part's mask lies inside its item, so the paint clip already cuts the published
rectangle the same way, and no shown part lies wholly outside its mask. The list shows its
children in the order the band walk placed them, which is slot order, so it calls no
`order_by_slot`; its loop over the placed children run in reverse is caught by the overlapping
row's list leg. The hit walk also reaching the announced slots is caught by
`harness_a_pinned_child_under_the_point_is_not_hit`. `begin` keeping the last pass while an `Err`
still empties the record, so that only a panic keeps it, is caught by the failed-layout row's
later pass with the assertions of the frame of the panic taken out. The runs: a part joined to a slot that does not follow it, and `order_by_slot` without
joining the sorted parts, are caught by `consecutive_slots_shown_whole_are_one_part`; the slots
of a part hit forward by the overlapping row; a refused geometry that keeps its pass's parts by
`a_geometry_the_walk_refuses_leaves_the_record_empty`; the carousel's mask sort dropped or
reversed by `harness_a_carousel_paints_its_largest_mask_last`; the carousel's `mask_extent > 0.0`
gate opened by `harness_a_carousel_item_with_an_empty_mask_is_not_shown`; each of the four
comparisons of `Part::takes` moved onto its edge by the hit-where-painted row; `begin` keeping
the parts while the pass runs by the failed-layout row. The poisoned-child row holds a
contract no line of this change implements alone: `commit` storing a pass whatever its
children's poison. Typos and lychee were not run.

### RC5

`cargo test --locked -p flui-widgets --tests`: 35 unit, 194 `widgets_it`, 22 perf and the
image, nested-scroll and routable targets passed; `cargo test --locked -p flui-widgets --doc`:
passed. `cargo clippy --locked -p flui-widgets --all-targets -- -D warnings`,
`cargo clippy --locked -p flui-material --all-targets -- -D warnings` and `cargo fmt --all
--check`: clean. Heli and nextest were not installed, so plain cargo ran. The tests are modules
`block_semantics` and `sliver_visibility` of `widgets_it`, over `flui_testing::scenario::Tester`,
named under RC5's Tests; the toggle and focus tests rebuild one mounted tree through a
`SharedSignal`.

cargo-gamma was not available, so each line of the two builds and of the sliver form of
`ExcludeFocus` was mutated by hand, one at a time, and the two modules run. Caught:

- `BlockSemantics`: the barrier set to `false` by both semantics tests; `default` made
  non-blocking, and the childless arm built without the barrier, by the default row of
  `block_semantics_hides_what_was_painted_before_it`.
- The default mode: the replacement swapped for the sliver by the no-extent test; the
  replacement ignored by `a_hidden_sliver_shows_its_replacement`.
- The offstage mode: the offstage flag held `false` by the no-extent test; the arm taken only
  while hidden (a remount on each toggle) by the toggle test; the ticker mode held enabled, or
  always added, by the animation test.
- The size mode: the opacity held at `1.0`, or at `0.0` when shown, the branch skipped, and the
  ignore-pointer without `hidden` by the size test; `always_include_semantics` held `false`
  and the ignore-pointer held `false` or `hidden` by the semantics test.
- Focus: `focusable_sliver()` replaced by the bare sliver in one arm at a time, by that arm's
  row of `a_hidden_retained_sliver_gives_up_focus` ("offstage", "offstage, animating", "size
  kept"), each at the key pressed after hiding, which still reaches the hidden button (2 presses
  against 1); traversal alone skips an offstage sliver, so before that key the offstage rows did
  not catch it. The exclusion held off in all arms by the same three rows, the exclusion
  ignoring `maintain_focusability` by its focusable row, and `ExcludeFocus` building the box
  form around a sliver by five of the module's tests.
- Each of the five `debug_assert!`s, removed one at a time, by
  `a_switch_without_the_one_it_requires_does_not_build_in_a_debug_build`, whose rows publish the
  content in a mode of their own once the check is gone.

Each retained arm, and what pins each wrapper it adds or leaves out (a dash: the arm builds no
such wrapper, and an offstage sliver neither paints nor takes hits, so none would show):

| Arm | Offstage | Ticker | Ignore-pointer | Opacity | Focus |
|-----|----------|--------|----------------|---------|-------|
| offstage | added: no-extent test, "offstage" | added: animation test, `maintain_animation` false | — | — | "offstage" focus row |
| offstage, animating | added: no-extent test, "offstage, animating" | absent: animation test, `maintain_animation` true | — | — | "offstage, animating" focus row |
| size kept | absent: size test | absent: toggle test, "size kept" (runs hidden) | size test; semantics test, both `maintain_interactivity` rows | size test; semantics test | "size kept" focus row; focusable row |

The toggle test's replaced row asserts no ticker state while hidden: its probe is unmounted
then, and the cell it would read holds the last value the shown probe wrote.

None survived. The mutations of the size and offstage arms other than the toggle's were run
before the focus wrapper went in; the wrapper sits inside each arm around the sliver and
changes none of what those lines decide. R9's record was read (requirements.md, the corrected rows): a barrier that
removes nodes cannot keep a platform adapter from announcing a live region added back to its
tree (AccessKit's `node_added` on Windows and macOS), so the restore test holds that the page's
nodes return under the ids and with the text they had, and R9, W6 and the test's name say that
and no more. Typos and lychee were not run.

### RC6

`cargo test --locked -p flui-objects`: 10 unit, 42 harness, 19 and 2 doc tests passed.
`cargo test --locked --no-fail-fast -p flui-widgets`: passed, the three `overflow_bar` tests
among them. In the release profile, `cargo test --locked --release -p flui-objects --test
render_object_harness family_overflow_bar` passed, so a negative or non-finite gap is taken as 0
without a debug assertion, and `cargo test --locked --release -p flui-widgets --test widgets_it
overflow_bar` passed its three tests, so the refusal holds there too (#188272). `cargo clippy
--locked -p flui-objects -p flui-widgets --all-targets -- -D warnings` (one crate at a time) and
`cargo fmt --all --check`: clean. The rows are the eight of `family_overflow_bar` and the three
tests of `crates/flui-widgets/tests/overflow_bar.rs` listed under RC6's Tests. Flutter 3.50.1's
`_RenderOverflowBar` was read for the behaviour; the bar keeps its loosened child constraints,
its centring of row children and its highest actual baseline, and departs where
`crates/flui-objects/ARCHITECTURE.md` ("An overflow bar decides its form once…") lists. The
right-to-left case of PR #82380 (a bar held wider than its row) is a case of
`harness_overflow_bar_mirrors_its_row_in_rtl`.

The intrinsic heights cannot take the layout's form in every case: `BoxIntrinsicsContext` offers
a child's intrinsics and no dry layout, so they decide by each child's maximum intrinsic width
bounded by the width. `harness_overflow_bar_intrinsic_heights_decide_by_intrinsic_widths` pins
the case where the two part (a line of words that breaks narrower than its maximum intrinsic
width: layout 20, intrinsics 40). The spread alignments' gaps are qualified rather than clamped:
a clamp of the free width at zero changed no row past the tolerance. A baseline-aligned parent
above a bar that is a relayout boundary keeps the old baseline when the bar's moves at an
unchanged size, a pipeline gap recorded in `docs/gaps.md` ("A baseline that moves below a
relayout boundary leaves its reader where it was").

cargo-gamma was not available, so mutations were applied by hand, one at a time, and the rows
run. The first round applied 28 to the render object and 9 to the widget and its update path,
and switched the render object's parent data to `FlexParentData` to see the refusal test fail.
The second applied 21 to the gap, the fit tolerance, the configuration comparison and the
baseline (each compared field made `true`, the update's early return skipped, the highest
baseline taken as the lowest or the last, the placement offset, the non-finite filter, the
baseline slots swapped, the reset before layout and the record after it dropped, the dry
baseline's offsets, child constraints and child baselines), and removed the two gap builders'
clamp under `--release`. The third applied 6: the update's drop of the recorded baselines
(caught by the cloned configuration of
`harness_overflow_bar_relays_out_only_for_a_changed_configuration`), and in the inspector a
changed default, a removed default, a removed unit, a removed field and an `alignment` that
always reads `None` (caught by `harness_overflow_bar_describes_its_configuration`). Every
mutant was caught but these. The non-finite filter and the dry baseline's child constraints
survived until the baseline row gained a child of infinite and of NaN baseline and a centre as
tall as its child under tight constraints; both are caught now. Two are equivalent: a
`SpaceBetween` row of one child without its guard computes a gap after the last child that
nothing reads (the single-child cases of `harness_overflow_bar_mirrors_its_row_in_rtl` pin its
offsets), and `create_render_object` handed a fixed direction is reconfigured by the element's
first build before the first layout (`Directionality::of_render_object`). The hit test's
reverse order was not mutated: with the gaps taken as at least 0, neither form overlaps two
children, so the order finds the same child. Typos was not run. Pull request: #3283.

### RC42

`cargo test --locked -p flui-rendering`: 48 unit (9 of them `virtualization`), 123
`rendering_it` (9 of them `virtualizer`; 1 ignored, as on `main`), the compile-fail, perf and
allocation targets and 88 and 17 doc tests passed; `cargo test --locked --doc -p
flui-rendering`: passed, the module's example among them. `cargo test --locked -p flui-objects`:
10 unit, 46 harness, 19 and 2 doc tests passed, every lazy-list row unchanged. `cargo test
--locked -p flui-widgets`: 35 unit, 206 `widgets_it`, 22 perf, the image, nested-scroll and
routable targets and the doc tests passed. `cargo clippy --locked -p flui-rendering -p
flui-objects -p flui-widgets --all-targets -- -D warnings` (one crate at a time) and `cargo fmt
--all --check`: clean. The growth bench ran once in test mode (`cargo test -p flui-rendering
--bench virtualizer -- structural_growth`). Heli and nextest were not installed, so plain cargo
ran.

**The shape.** `splice(at, removed, inserted, anchor) -> Result<SplicedAnchor,
SpliceOutOfRangeError>`, not the `-> Option<AnchorCorrection>` this task first named: the correction
is measured against an anchor, and a caller that could neither pass the anchor it saw nor read
back where the splice moved it could not chain two splices or correct against the row on
screen. The caller passes its anchor as it does to `set_measured` (one past the end leaves the
stored anchor and returns no correction), and `SplicedAnchor` carries the anchor where it landed
and the correction. An `at` past the end is `SpliceOutOfRangeError` in every build and changes
nothing; `set_measured` past the end, which a debug build asserted on, likewise returns `None`
in every build. design.md ("The offset index") and design-parity.md (W9) state the shape. The
owner has not yet accepted the signature change.

**The correction** is the change of the anchored position: after the splice,
`offset_of(anchor.0) + anchor.1` is the position before it plus `delta`, so the two fields of
`SplicedAnchor` describe one landing. It is the sum of the extents the edit inserted less those
it removed above the anchor, read from the runs the tree cut, not the difference of the anchor's
offset before and after (two prefix sums over differently grouped trees, which differ in the
last bits for an edit that moves nothing). A removed anchor lands on the leading edge of the
item at `at`, of the last item when the edit took the tail (its own extent included), or at
`(0, 0.0)` when the edit took every item, and its correction includes the sub-offset into the
removed item; one pushed past the end of an endless list lands on the last item with no
correction, its content gone.

**The order.** A splice's correction is relative to the scroll offset its anchor was observed
at; the corrections a pass's walk measures are relative to the offset that pass started from.
Summed into one accumulator, the first pass after a splice would measure its rows against the
row the old offset now shows. So a sliver returns the sum of its splice corrections as the
correction of a pass that does nothing else, before its walk queries, and never adds them to the
accumulator: the splice and `AnchorCorrection` documentation, the module documentation,
ADR-0051 (decision 1 and its summary), ARCHITECTURE.md, design.md and design-parity.md W9 state
it. No sliver called `splice` then, so ADR-0051 decision 1 had a bullet in `docs/gaps.md`. The
tree, its first caller, returns the measured move of its shown row instead of the sum, and
[ADR-0417](../../../adr/ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md)
supersedes the sum for a structural edit; RC9's entry says so.

**Seams.** The cut widens to the end of the run after the edit, which is rebuilt with the
inserted run as one leaf; that leaf holds fewer than `MIN` runs, so the join merges it into the
head's last leaf and coalesces that seam too. A splice leaves no two equal runs side by side, in
one leaf or across two. A point update (`set`) can still leave equal runs in neighbouring leaves,
as it did before; the run count is a cost, not an invariant the tree or the virtualizer reads.

**Tests through the public API**, in `crates/flui-rendering/tests/virtualizer.rs`, a module of
`tests/main.rs`: `a_splice_keeps_the_extents_on_both_sides` (a replacement, an insert at the top,
a delete to the end, a removal clamped at the end, a splice into an empty list and one that
removes every item; it also holds the running mean and that a splice removing every measurement
leaves no phantom total), `a_splice_moves_the_anchor_with_its_item` (chained through the returned
anchor, a caller's anchor that overrides a stale stored one, and one past the end that does not),
`a_splice_above_the_anchor_returns_its_correction`,
`a_splice_that_moves_no_content_returns_no_correction` (extents `0.1 * (i + 1)`, which do not sum
exactly: a removal at the anchor's leading edge and an extent-neutral replacement above it return
`None`, and the test first asserts that the anchor's offset difference is not `0.0`, the residue
an offset difference would return), `a_splice_of_a_removed_anchor_lands_on_the_edit` (in the
middle, at the anchor's leading edge, a pixel into it, with the whole tail and with every item,
each with a sub-offset, and each checked against the one-landing invariant),
`a_splice_correction_is_applied_before_the_next_query` (the sequence: a splice at item 100 above
an anchor at 200, its correction applied to the scroll offset, the next query finding the moved
anchor at the top and a growth below it owing nothing; and the stale order, which queries item
200 and owes +50 for a row the user is not looking at),
`a_splice_or_a_measure_past_the_end_changes_nothing`,
`an_insert_into_an_endless_feed_drops_no_measurement` (item 0 measured, ten estimates pushed off
the sentinel, the count and mean unchanged) and `extent_of_returns_what_set_measured_stored`
(12.345, 33.3, then 100.0, where `offset_of(3) - offset_of(2)` is 99.99999999999999, which the
test asserts first).

**Tests beside the tree**, in `crates/flui-rendering/src/virtualization/tests.rs`, because they
read its invariants: `a_splice_leaves_no_equal_runs_side_by_side` (100,000 items with every
fiftieth measured, depth at least 4: no seam, and the run count twice the measured count, after a
removal and a replacement that join equal runs, an insert and a long delete),
`a_splice_of_an_unbounded_list_keeps_it_endless`,
`a_splice_past_the_sentinel_truncates_a_deep_tree` (forty distinct runs around one of nearly
`usize::MAX` items: ten inserted at the top push the last ten measurements off, and an insert of
`usize::MAX` itself is clamped to the room left, with the count, the mean and the extents on both
sides of the cut), `a_join_that_overflows_the_root_grows_the_tree` (144 distinct runs bulk-loaded
into twelve full leaves under a full root; an insert before the last item overflows the leaf and
the root, and the depth rises by one), `a_coalescing_write_borrows_or_merges_its_leaf` (57
distinct runs in leaves of `[6, 6, 6, 6, 6, 6, 6, 6, 9]`; a write at a neighbour's extent
coalesces in a leaf at `MIN` and merges it, borrows from the left, then borrows from the right,
each with the leaf shapes, the invariants and every extent asserted) and
`splice_matches_the_item_wise_model`: against `Vec::splice` on the `Vec` oracle of the existing
property test (the tree has no item-wise insert or delete), over measured heads of up to 2000
distinct runs, trees of depth 1 to 4, with caller anchors in and out of range and stored anchors
moved by `scroll_to_item`, it holds every item's `extent_of` exactly, the offsets, the total and
its tag, the measured count and mean, the balance and uniform leaf depth, the anchor, a correction
of `None` wherever nothing moved and the model's change of the anchored position elsewhere, and
that a splice never adds a seam. `invariants_hold_under_random_ops` is unchanged; the invariant
check it shares refuses leaves at different depths and an internal root with a single child.
The tree's module header says what reaches the borrow and merge repairs and the root's growth.

**Mutations.** cargo-gamma was not available, so mutations were applied by hand, one at a time,
and both test sets run (`--lib virtualization`, `--test rendering_it virtualizer`). Caught, in
the tree's splice: the tail-side widening dropped (the seam test and the property test), the leaf
merge in `merge_or_split` left uncoalesced, the removed and prefix bounds of the tally widened,
the measured count left out of the tally, the `inserted.min(room)` clamp, the trail's far-end
truncation, its dropped count and its dropped total, the `after.is_measured()` guard of that tally
(by `an_insert_into_an_endless_feed_drops_no_measurement`), the tail's far-end truncation and the
inserted extent zeroed. In the tree's repairs: `Piece::grown`'s split given a wrong summary (the
root-growth test and the property test) and left a level short (the property test only: in the
root-growth test the last join's height is discarded, so that mutant is equivalent there), the
borrow from the left and from the right each skipped, the merge given the wrong pair, and each of
the three summary refreshes after a borrow or a merge left out (all by
`a_coalescing_write_borrows_or_merges_its_leaf`). In `Virtualizer::splice`: the refusal past the
end loosened, the caller's anchor bound widened and its adoption inverted, the correction after
the edit without its removed part, inside the removed range zeroed, for an emptied list zeroed,
for the tail without the last item's extent, the sub-offset left out of the correction for each
of the three removed landings, the sub-offset kept when an anchor lands on the edit and when one
is pushed off the end, every correction returned for an out-of-range anchor and for a zero delta,
and the phantom-total reset; `set_measured`'s refusal loosened. The head-side widening the first
version of this fix had survived: it was redundant, since the join coalesces that seam, and it
was removed. The first round of this task's mutations (35, on the first version) is in git
history; its equivalents (the two empty-piece returns of `join`, the two no-op guards of the
splice) still hold.

**Owns, beyond the frozen files.** The splice changes a rule other files stated, so this task
also corrected them: `crates/flui-rendering/benches/virtualizer.rs` (the growth bench drives
`splice` at index 0, where it drove `set_count` and called that an O(log n) front insert),
`crates/flui-rendering/Cargo.toml`'s bench and proptest comments, `ExtentTree`'s cost line, the
tree's module header and its repair helpers, which named an item-wise insert and remove the tree
does not have, every production `unreachable!` and `expect` of the tree (each now names its
invariant with `BUG:`), `crates/flui-rendering/ARCHITECTURE.md`, ADR-0003 (§1's list of the
module's surface, which now names `SplicedAnchor` and `SpliceOutOfRangeError`, as the module
documentation's list does), ADR-0051 (its summary and decision 1), the ADR-0051 bullet of
`docs/gaps.md`, this spec's design.md, design-parity.md and requirements.md, and RC9's entry
(the bullet it rewrites). The public-API tests moved to `tests/virtualizer.rs`, a new module of
`tests/main.rs`.

Neither new `pub` method has a production caller yet; the follow-ups are named. `extent_of`'s is
RC8: `AuthoredExtents` lays a child out at the extent it stored, read back with `extent_of`
(design-parity.md, W8, "Offsets and layout"). `splice`'s is RC9, which depends on RC8: the tree
sliver's layout applies each roster edit as a `splice` with a placeholder anchor and reads no
correction from it, its settlement measuring the move of the shown row instead, as ADR-0417 decides
(design-parity.md, W9, "Every writer of the index"). Typos and lychee were not run.

### RC7

The first step ran #27827's case. The thread was not read: `gh api` was refused access to
`flutter/flutter` in the session. Flutter 3.50.1's source has the issue's two regression tests
(`packages/flutter/test/painting/paint_image_test.dart`, "centerSlice tolerates floating-point
rounding when scale divides unevenly" and "centerSlice does not throw when the destination rect
is smaller than the slice borders"), and `paintImage` skips its slice assertion when the borders
do not fit, so requirements.md's row no longer calls it open. The same
inputs through a mounted `RenderImage` (a 208x142 image at scale 3, the box forced): the slice
`(15.5, 15.5)–(16.5, 16.5)` into 100x46 records six regions, the horizontal borders at their
logical 5.17 and 63.83, the vertical ones (47 logical) shrunk in proportion to 5.06 and 40.94,
and the middle row, left with no height, not drawn; `(15, 15)–(17, 17)` into 200x100 records
nine with 5x5 logical corners; the first slice into 20x10 and into 1x1 shrinks the borders on
both axes. Nothing asserts or panics, and the scale is applied. One residue: a middle column
shrunk to nothing is recorded with a positive width below a hundredth of a pixel, which draws
nothing. No defect, so no gaps entry.

Tests: the facade's `image_paint_readbacks` table (`tests/image_paint_readback.rs`), with rows
`an_image_is_tinted_by_its_colour_and_blend_mode`, `an_image_is_faded_by_its_opacity`,
`an_image_of_zero_opacity_paints_nothing`,
`a_tinted_image_keeps_its_transparent_pixels_transparent` and
`a_fully_transparent_tint_with_src_in_hides_the_image`; each samples the mounted image with the
property unset, then sets it on the mounted object, holds that the edit marks paint alone, and
samples the next frame. The facade's two readback tables run through one `run_rows` in
`tests/main.rs`, which carries the test crate's one `disallowed_methods` allowance (ADR-0303
§5) and discards each failed row's payload with `discard_payload`. `family_image_paint`
(`crates/flui-objects/tests/harness/image_paint.rs`) has two rows:
`harness_image_intrinsics_are_finite_before_the_image_resolves`, and
`harness_image_paint_properties_mark_paint_only_on_a_change`, which reads the impact each
setter returns: paint alone on a change, nothing for the value already held, an opacity of 2
after 1 and NaN after 0 included. `changing_an_images_colour_blend_mode_or_opacity_repaints_it`
in `flui-widgets`' `image` target mounts an `Image` with all three set over the scenario tester
and changes one at a time. `RawImage::create_render_object` sets none of the three: a render
element is born dirty and every build pushes its configuration through `update_render_object`
after the mount (`RenderBehavior::build_into_views`, `crates/flui-view/src/element/behavior.rs`),
so the first build is their one source, and the widget test's mount reads it. The readbacks
live in the facade because no crate below it has both the pipeline and `HeadlessRenderer`; CI's
two GPU readback steps, the nightly platforms' and the `gpu-readback` group of
`.config/nextest.toml` take the module by name, and `docs/testing.md` states the filter.

`FLUI_REQUIRE_GPU=1 cargo test --locked -p flui --no-default-features --test facade_it --
--ignored --test-threads 1` on lavapipe: both readback tables passed with `WGPU_BACKEND=vulkan`
and with `WGPU_BACKEND=gl`. `cargo test --locked -p flui-objects`: 10 unit, 43 harness, 19 and
2 doc tests passed. `cargo test --locked --no-fail-fast -p flui-widgets --tests`: 35 unit, 206
`widgets_it`, 22 perf, 2 `image`, 1 nested-scroll and 1 routable passed (`image_async` and
`image_network` hold no test without their features); with `--features images,asset-images`
the `image`, `image_async` and `image_network` targets passed 3, 3 and 4. `cargo clippy
--locked --all-targets -- -D warnings` for `flui-objects` and `flui-widgets`, `cargo clippy
--locked -p flui --no-default-features --tests -- -D warnings` and `cargo fmt --all --check`:
clean. `cargo doc -p flui-widgets --no-deps` with `-D warnings` reports nothing in the image
module (it fails on four private links under `navigator/`, which this task does not touch).
Heli and nextest were not installed, so plain cargo ran.

cargo-gamma was not available, so each changed line was mutated by hand, one at a time. Caught
by the readbacks: the filter or the paint left out of the draw, the opacity's condition
inverted, the blend mode ignored in the filter, the default mode made source-over, the opacity
not clamped (the NaN row), `set_color` or `set_opacity` returning no impact, and `set_opacity`
returning layout. Caught by the setter row: each of the three setters returning layout, each
with its equality guard taken out, and the opacity compared before it is clamped. Caught by the
widget test: the widget's default mode source-over, each builder ignored, the blend mode dropped
between `Image` and its leaf, each setter left out of the update, and `update_paint` left out of
`update_render_object`. The intrinsics row caught the overflow cap taken out of
`compute_size`. Typos and lychee were not run, and the change to the GL step, which only main
runs, still needs `gh workflow run CI --ref` on the branch.

### RC12

Built: `SliverConstraintsCell` (`crates/flui-objects/src/layout/sliver_constraints_cell.rs`)
with `SliverLayoutDimensions` and `SliverBuildInput`, the sliver half of ADR-0017's seam. It
keeps the box cell's mailbox shape and is serviced by the same registry through
`BuildDuringLayoutCell`, so the delivered-rebuild rule stays in one place for both builders.
Its edge trigger compares what the builder is built from: the dimensions, which a scroll does
not change, or the whole constraints. `RenderSliverLayoutBuilder` publishes its constraints
and lays its child out through `sliver/pass_through.rs`. `SliverLayoutBuilder`
(`crates/flui-view/src/element/sliver_layout_builder.rs`, re-exported by `flui-widgets`) has
`new` (dimensions) and `of_constraints`; a widget rebuilt with the other constructor sets the
cell's input in `update_render_object`, and its element, its own layout-builder scope, builds
only in `service_layout_builders`, after the frame's layout has published, so a switched
builder never builds from the constraints of an earlier frame. That pass commits the cell of
every scope it rebuilt, whether its constraints changed or the widget asked, so the cell learns
what its element last built from in one place and the layout that follows a switch does not
build again. A builder that panics is
replaced by the error view inside a `RenderSliverToBoxAdapter`, since the builder lays its
child out as a sliver. `RenderSliverFractionalPadding` resolves a `RenderSliverPadding` of
`fraction` times the viewport's main-axis extent on each layout, and keeps the trait's
child-position hooks, which nothing calls; it pads nothing when the two insets together are not
finite, and
`try_new` refuses a negative or non-finite fraction with `SliverPaddingFractionError`.
`SliverFractionalPadding` is its widget. `PageView::pad_ends` (default on) wraps the pages in a
padding of half what a page leaves of the viewport, and adds nothing at a fraction of 1 or more.
The page count is the pager's own cell, written by `build` and read by its listener and its
page action; the pager lends it to its controller through a `PageCountAttachment` that it drops
on a controller swap and at disposal, so `PageController::page` reads the count of the pager
attached now and of no other. `ScrollMetrics::at_the_end` is the one rule for the end of a
range longer than half a logical pixel, and it holds within half a logical pixel on every display
(`END_SLOP`): the controller reads a position, which has no pixel ratio, and the snap agrees
with it. There the current page is at least the last one, a `PageSnap` release at rest over
pages narrower than the viewport stays, and a turn back skips the pages that share the end (R8
states which those are). The fraction of
`SliverFractionalPadding` is not capped at 0.5: above it, the two insets together are longer
than the viewport.

Not built: a scroll offset set before the first frame is lost under a sliver builder, as under a
box `LayoutBuilder` in a `SliverToBoxAdapter`; [gaps](../../../gaps.md#a-layout-builder-in-a-scroll-view-loses-the-scroll-offset-set-before-the-first-frame)
holds it with what a fix needs.

Tests. Harness (`crates/flui-objects/tests/harness/sliver_layout_builder.rs`, the family
`family_sliver_layout_builder`): `harness_sliver_layout_builder_passes_its_dimensions_to_its_cell`
(four axes, both inputs, a scroll and a resize),
`harness_sliver_constraints_report_the_logical_scroll_direction` (four axes, idle, forward and
reverse), `harness_sliver_fractional_padding_pads_by_the_viewport_fraction` (four axes, hits at
both insets, a resize, an unbounded shrink-wrapping viewport, two insets that overflow, refused
fractions, the setter's impact). `RenderSliverLayoutBuilder` also
joins the rows of `sliver_pass_through.rs`
(`harness_a_sliver_proxy_reports_its_child_geometry_and_passes_hits_to_it`,
`harness_a_sliver_proxy_forwards_its_child_correction_unless_hidden`,
`harness_a_childless_sliver_proxy_has_zero_geometry`), both new types have rows in
`configuration.rs`, `a_sliver_layout_builder_describes_what_it_is_built_from` reads its `input`
for both forms and its `needs_build` before and after a commit, and `SliverConstraintsCell` is
held `!Sync`. `flui-view`'s `a_sliver_layout_builder_leaves_the_registry_when_it_is_unmounted`
(`crates/flui-view/tests/sliver_layout_builder.rs`) reads the registry's count after a parent
drops the builder. Widget tests (`crates/flui-widgets/tests/sliver_layout_builder.rs`, over the
scenario tester): `a_sliver_layout_builder_rebuilds_only_when_its_dimensions_change` and
`a_sliver_layout_builder_of_constraints_rebuilds_on_a_scroll` (each also hands down another
closure of its form), `a_sliver_layout_builder_switched_to_its_constraints_builds_for_its_offset`
(the switch in the frame that scrolls back), `a_sliver_layout_builder_switched_at_rest_builds_once`
(a switch whose child lays the builder out again counts one build),
`a_sliver_layout_builder_adopts_its_child_geometry`,
`a_rebuild_requested_during_layout_is_delivered_and_the_next_one_too` (a table over
`LayoutBuilder`, `SliverLayoutBuilder::new`, `SliverLayoutBuilder::of_constraints` and a sliver
builder under a box one),
`a_panicking_sliver_layout_builder_shows_the_error_view_until_it_recovers` (both forms, a panic
on the first build and one after a successful build, each with the recovery). In
`crates/flui-widgets/tests/sliver_fractional_padding.rs`:
`a_sliver_fractional_padding_pads_by_its_current_fraction`. In
`crates/flui-widgets/tests/page_view.rs`: `a_padded_page_view_centres_its_first_and_last_page`,
`an_unpadded_page_view_leaves_no_blank_space` (fractions of 1 and 1.5 with the padding asked
for), `an_unpadded_page_view_reaches_its_last_page` (a release at rest at the end, and rows
whose range is zero and within half a logical pixel),
`a_page_overlapping_the_viewport_edge_is_hit_where_it_is_painted`,
`a_page_controller_forgets_the_page_count_of_a_pager_it_left`,
`a_page_controller_keeps_the_page_count_of_a_pager_that_takes_it_over`,
`a_page_view_given_another_controller_lends_it_its_page_count`. `snap_policy_targets` (run by
`contracts::nested_scroll_channel`) holds `PageSnap` at a ratio of 2 at the end of a range that
stops short of a page, on both sides of half a logical pixel and of the device slop, at the fling
tolerance and past it, over ranges of half a logical pixel and less, and for pages wider than
the viewport, which snap to a page at the end.

`cargo fmt --all --check` and `cargo clippy --locked -p <crate> --all-targets -- -D warnings`
for `flui-objects`, `flui-view` and `flui-widgets`: clean. `cargo test --locked --no-fail-fast
-p flui-objects`: 14 unit, 54 harness (1 ignored), 19 and 2 doc tests passed. `-p flui-view`:
39 unit, 1 error-view, 8 perf, 109 `main` and 25 and 16 doc tests passed. `-p flui-widgets`:
35 unit, 2 `image`, 1 nested-scroll, 26 perf, 1 routable, 254 `widgets_it` and 73 and 3 doc
tests passed. `tools/prose-check.sh origin/main` prints nothing. No `app_start` or `list_10k_`
scenario mounts what this task changes (the acceptance app has no pager and `ListView` is
untouched), so the workspace perf command was not run; the `flui-widgets` perf target, which
holds the `list_10k_` scenarios, passed. Heli and nextest were not installed, so plain cargo
ran.

cargo-gamma was not installed, so each changed line was mutated by hand, one at a time, and
the tests rerun. Caught: in the cell, the first publish not raising the flag, the dimensions
compared as whole constraints and the whole constraints compared as dimensions, the cross-axis
extent read from the main axis, `commit` leaving the flag raised, `set_input` a no-op, the
snapshot's `input` labels swapped, its `needs_build` fact fixed at false; in the render object,
no publish, a zero geometry in place of the child's, hits not passed on; in the element, no
registration in `on_mount`, no unregistration in `on_unmount`, `update_render_object` not
setting the input, `should_skip_rebuild` always true and always false, either half of its
closure comparison always true, a builder's view never wrapped in the box adapter and always
wrapped; in the build owner, a frame's global build accepting a layout builder's own element
instead of deferring it (the switch test then sees the child built for the scrolled offset), the
registry committing only the cells whose constraints changed (the switch at rest then builds
twice); in
the padding, the inset taken from the cross-axis extent, the non-finite guard removed, the guard
on one inset in place of the two together, the axis swapped, a negative and an infinite fraction
accepted, `set_fraction` without its equality check, the widget not setting the fraction, the
widget not refusing a fraction, hits not passed on; in `PageView` and its snap, no end padding,
the padding not halved, the zero-padding filter removed, the last-page clamp removed, the guard
for a range that has no end put back as a plain comparison with zero, the end slop removed,
either use of the end slop replaced by the device's rest slop, the range compared with `>=` and
the end with `>`, the skip of the turn back removed, `PageSnap`'s rest at the end removed, taken
at any release speed, taken for pages as wide as the viewport or wider, and its fling tolerance
taken strictly, the page count not written in `build`, the page action counting no pages, the
attachment not lent, a swap that does not register again, a detachment that clears nothing, a
detachment that clears the controller's count whoever holds it (survived until the takeover
test mounted the new pager shallower than the old, so that it attaches first), `previous_page`
from the first page turning to page 1, the page listener reading the raw page. Two
`.max(0.0)` calls, on the inset and on the validated fraction, could not be shown by any
mutation and were removed.

### RC34

Built: `RenderFirstThatFits` with `FitAxes` (`crates/flui-objects/src/layout/first_that_fits.rs`)
and its widget `FirstThatFits` (`crates/flui-widgets/src/layout/first_that_fits.rs`). Every
alternative but the last is laid out once, in order, under the incoming constraints loosened
with the maximum lifted on the chosen axes (`Both` by default); the first whose size is within
the incoming maximum is shown at that size and not laid out again. When none fits the last is
laid out once under the incoming constraints; it is never probed. The alternatives after the
choice are not laid out. The child sits at the top left and the object takes its size
constrained by the incoming constraints. A degraded probe (`descendant_layout_degraded`: its
layout or a node in it failed, it is poisoned, or it serves a cache a degraded pass built) ends
the probing on the last alternative, since a refused size is answered with a zero that would
fit; the dry layout ends at a dry size the walk would refuse (`validate_layout_output` against
the probe constraints). The
shown slot and its baselines are one record of the object, cleared when a layout starts and
written only when `validate_layout_output` accepts the size, so a failed or refused layout shows
nothing until one succeeds; paint, hit testing, `visits_child_for_semantics` and the actual
baseline read it. The intrinsic sizes are the first alternative's, and the dry layout and the
dry baseline make the layout's choice while no alternative the layout lays out is degraded: a
dry layout sees none of that, so then the dry choice may name an alternative the layout passed
over, or size a last alternative whose layout the walk refused.

Two consequences of the frozen pipeline are recorded in `docs/gaps.md` rather than fixed here,
since a box layout context answers only whether some layout of the pass was degraded and tells
no stand-in of this pass from an old degraded cache or a poisoned child's stand-in. An
alternative that recovers below a relayout boundary keeps serving the degraded cache, so the
object passes over it until it is marked itself
([gaps](../../../gaps.md#a-layout-that-recovers-below-a-relayout-boundary-leaves-the-nodes-above-it-degraded)).
A pass whose probe fails commits the last alternative while the walk keeps the object needing
layout, so hit testing and semantics reach the last alternative before paint does
([gaps](../../../gaps.md#a-lazy-sliver-whose-childs-layout-fails-is-hit-and-published-before-it-is-painted)).
Under tight constraints the object is a relayout boundary of one size whatever it shows, so a
new choice that moves the baseline does not reach a baseline-aligned parent: the
[gaps](../../../gaps.md#a-baseline-that-moves-below-a-relayout-boundary-leaves-its-reader-where-it-was)
entry for that names it beside `RenderOverflowBar`.

The pipeline accepts a mounted child that a layout skips, so no frozen crate changed. A dirty
child marks its parent, which skips it again, and keeps its flag; `flush_layout` drops a queued
entry with no cached constraints and keeps its flag
(`crates/flui-rendering/src/pipeline/owner/layout.rs:206-254`); a skipped relayout boundary is
queued by the mark walk (`crates/flui-rendering/src/pipeline/scheduler.rs:306-317`) and laid out
alone under its cached constraints; and paint
(`crates/flui-rendering/src/pipeline/owner/paint.rs:1006-1017`), hit testing
(`crates/flui-rendering/src/pipeline/owner/hit_test.rs:192-197`) and semantics
(`crates/flui-rendering/src/pipeline/owner/semantics.rs:813-818`) pass over a child whose
placement stamp is not its parent's current layout
(`crates/flui-rendering/src/storage/state/offset.rs:150-154`; stamps are written only for the
children a pass laid out, `crates/flui-rendering/src/pipeline/owner/subtree_arena.rs:164-176`).
A child never laid out has no stamp and reads as placed, so the object's own paint, hit test
and semantics visit read its record. `RenderTheater` relies on the same for its offstage entries
(`crates/flui-objects/src/layout/theater.rs:29-42`).

Decisions the spec left open: the record is the object's own `Option<Shown>`, since
`SliverParts` is a sliver's record; the shared row
`harness_first_that_fits_hits_and_publishes_a_child_only_where_it_paints` runs, though
`every_keeper_of_a_shown_record_runs_the_shared_row` detects only `OverflowClip` and
`SliverParts` fields and was not extended; the hit test does not check the object's own size,
since the child lies inside it and paint does not clip; an actual baseline is taken from the
walk, which answers only finite distances, and a dry baseline that is not finite is left out.

Tests. Harness (`crates/flui-objects/tests/harness/first_that_fits.rs`, the family
`family_first_that_fits`): `harness_first_that_fits_shows_the_first_alternative_that_fits` (the
probes' constraints, a size exactly the maximum, a minimum, a baseline that is not finite, no
alternative), `harness_first_that_fits_lays_each_alternative_out_once_per_pass` (passes on one
axis, a tight pass that makes the last a relayout boundary, a skipped boundary and a skipped
child marked dirty, then idle frames),
`harness_first_that_fits_falls_back_to_its_last_alternative` (a filling first alternative,
poisoned until the layout settles), `harness_first_that_fits_hides_the_others_from_hits_and_semantics`
(the published labels, hits at a switch, the hidden alternative still under the layout in the
render tree, a failed layout, and a size the walk refuses under an overflow box that keeps its
own size), `harness_first_that_fits_on_one_axis_ignores_the_other`
(three axes, the probes' constraints, `set_axes` and its impact, a change of axes in place),
`harness_first_that_fits_dry_layout_makes_the_same_choice` (ten cases, among them an
alternative whose size follows its maximum, probed and last, a probe whose size lies outside the
probe constraints, and a baseline that is not finite, each pumped eight frames and
settled, plus the intrinsics). The shared row
`harness_first_that_fits_hits_and_publishes_a_child_only_where_it_paints` (in `shown.rs`), a
row of `configuration.rs` and its `shown` layout fact. Widget tests
(`crates/flui-widgets/tests/first_that_fits.rs`, over the scenario tester):
`a_layout_builder_in_an_alternative_builds_once_per_pass_and_settles` and
`a_first_that_fits_hands_its_axes_to_its_layout`.

`cargo fmt --all --check` and `cargo clippy --locked -p flui-objects -p flui-widgets
--all-targets -- -D warnings`: clean. `cargo test --locked --no-fail-fast -p flui-objects -p
flui-widgets`: `flui-objects` 14 unit, 55 harness (1 ignored), 19 and 2 doc tests passed;
`flui-widgets` 35 unit, 2 `image`, 1 nested-scroll, 26 perf, 1 routable, 256 `widgets_it` and
73 and 3 doc tests passed. `tools/prose-check.sh origin/main` prints nothing. Heli, nextest and
cargo-gamma were not installed, so plain cargo ran and each changed line was mutated by hand.

Mutations caught: `fits` with `<` on either axis or either axis left out; `lifts_width` or
`lifts_height` true only for `Both`, `lifts_width` true for `Vertical`; the probe never lifting
and always lifting; the probe keeping the incoming minimum width or height; the last alternative
probed; the fit check dropped; an alternative that does not fit ending the probing; a degraded
probe not ending it, and degradation ignored; the dry probe's finiteness check dropped, and the
dry probe accepting any finite size, one outside the probe constraints included; the probe
constraints of a probed choice replaced by the
incoming ones in the dry baseline; no alternative taking the biggest size, in the layout and the
dry layout; the last laid out under the probe constraints, in the layout and the dry layout; a
probed choice laid out again under the incoming constraints, and measured again in the dry
layout; the child placed off the origin; the size left unconstrained; the record not cleared;
the record written for a size the walk refuses; the dry baseline's finiteness filter dropped;
the baseline slots swapped and the ideographic read as alphabetic; each intrinsic answering 1 with
no children or reading the last child; paint dropped and painting the first child; every child
published; the first child hit; `set_axes` with its equality inverted and with no impact; the
`shown` layout fact not written; the widget not setting the axes on an update. Equivalent:
`position_child(slot, Offset::ZERO)` dropped, since a child's offset is seeded from the one it
last committed, which this object only ever sets to zero (kept for a child adopted with
another parent's offset); `FitAxes::Both` as the inspector's default replaced, which changes only
whether the field prints at its default and which no row of any render object reads; the
widget's `create_render_object` not setting the axes, since the first build pushes the
configuration through `update_render_object`
(`crates/flui-view/src/element/behavior.rs:1412-1415`).
Two lines survived and were removed: the finiteness filter on the actual baseline, which the
walk applies, and the hit test's check of the object's own size, which holds its child within
it. One was removed on reading, before the run: the check of only the lifted axes in `fits`,
which now reads both, since on the other axis the walk refuses a laid-out size outside the
probe constraints and the dry choice refuses a dry one.

### RC10

Built: `crates/flui-objects/src/sliver/child_sized_header.rs` holds `RenderPinnedHeaderSliver`,
`RenderSliverResizingHeader`, the record they write and the geometry they share.
`HeaderFrameRecord` is the one owner of what a header's layout decided: a layout that measured
its extents writes a `HeaderLayout` (minimum and maximum extent, scrolled under), and when the
value differs from the last one it runs the wake the widget installed, through an `Obligation`
that stays owed until a wake returns, so a wake that panics poisons that layout and the next
write delivers again. The wake runs and a replaced wake drops with no borrow of the record held.
Scrolled under means an overlap above zero or a scroll offset above zero. The pinned header lays
its child out under an unbounded main axis and takes its extent as its scroll extent, maximum
paint extent and obstruction, with a minimum and maximum equal to it. The resizing header
measures its minimum from a minimum prototype (zero without one) and its maximum from a maximum
prototype, or from the child's maximum intrinsic extent without one, asked before any child is
laid out and raised to the minimum; the child shrinks between them by the scroll offset, the
obstruction is the minimum and the maximum paint extent the maximum. `HeaderPrototypes` names
which prototypes the children hold after the child, and children that differ are a
`ContractViolation` that states the count the flags name and the count found, up to three. Both
headers paint at most the room after the overlap, nothing when a parent reports an overlap past
the remaining paint extent, keep the layout extent within the paint extent, and take a cache
extent of the child. A stand-in is not a measure (ADR-0054): a prototype or a pinned header's
child that `measure_box_child` answers with `StandIn`, an intrinsic query after which
`descendant_layout_degraded` holds, a non-finite intrinsic, and the intrinsic of a child whose
last layout under the header was a stand-in or degraded the pass (a poisoned child answers from
its cache, or with zero, and degrades nothing) leave the header on both extents of its last
measured layout (zero for each stand-in before one), and it writes nothing; a resizing header
whose own child is a stand-in takes the extent it offered the child and still writes its
extents. Both headers clear `measured` when a layout starts and set it before the wake runs,
and write it, the record's extents and scrolled-under flag in `inspect_layout`, with the shown
count for the resizing one. `check_children` compares the count it is given with the flags and
states that count in the refusal, so the count the layout passes is the one the comparison
reads. The prototypes are laid out and
never painted, hit or shown. The floating header of RC11 can join the file as a third render
object over the same record and geometry.

`Obligation::take` (`crates/flui-foundation/src/panic/commit.rs`) built its obligation with an
eager `then_some`, so a take that found nothing owed dropped one undischarged and raised the
flag; it builds it with `then` now, and the record takes without reading the flag first.

In `flui-widgets`, `HeaderFrame` (`crates/flui-widgets/src/scroll/header_frame.rs`) is the
inherited view the header puts above its child and above each prototype, and
`HeaderFrame::of(ctx)` returns `Option<HeaderLayout>`: `None` outside a header and before its
first measured layout reaches the child. `HeaderFrameState`, the state of both widgets, creates
the record in `create_state` and installs a wake when a post-frame lane exists: the wake
schedules one post-frame callback that rebuilds the header with `RebuildReason::StateChange`, so
the child follows one frame late and a scroll that changes no value runs nothing. Every
presentation installs the lane with its pipeline owner (`crates/flui-runtime/src/presentation/assembly.rs`),
so a header that lays out has one. `PinnedHeaderSliver` and `SliverResizingHeader`
(`.min_extent_prototype(..)`, `.max_extent_prototype(..)`) build private render views; the
resizing one mounts each prototype inside `ExcludeFocus`, a disabled `TickerMode` and its
`HeaderFrame`, and sets the flags from the prototypes it holds in `update_render_object`. The
group rows passed over the existing groups, so `sliver_main_axis_group.rs` and
`sliver_cross_axis_group.rs` are unchanged.

The child-sized case of `a_pinned_header_keeps_a_following_clip_at_its_edge` is built with RC3,
in its table (see RC3 below). The refusal of a child count states it only up to three (R7 asks
for both numbers): `RenderError::ContractViolation` carries a static message, and an owned one is a
change to `flui-rendering`. A defect found here that predates this task is in `docs/gaps.md`: a
sliver under a pinned header in a main-axis group publishes the part the header covers
([gaps](../../../gaps.md#a-sliver-under-a-pinned-header-in-a-main-axis-group-publishes-the-part-the-header-covers)).
A poisoned node answers an intrinsic query without degrading the pass, and only a change to
`flui-rendering` can tell a parent so. The resizing header covers a poisoned child and a
descendant that stays poisoned; a descendant of the child that recovers in the pass its poison
answered is in `docs/gaps.md`
([gaps](../../../gaps.md#a-poisoned-node-answers-an-intrinsic-query-as-if-it-measured)).

Tests. Harness (`crates/flui-objects/tests/harness/child_sized_header.rs`, the family
`family_child_sized_header`): `harness_pinned_header_takes_its_extent_from_its_child` (four
axes at three offsets, a child that grows while pinned, a childless header, a header in the
cache area), `harness_pinned_header_taller_than_the_viewport_stays_finite` (both headers, four
axes at four offsets, the cache extent, the child's origin, a shrink-wrapping viewport),
`harness_resizing_header_never_paints_hits_or_publishes_its_prototypes`,
`harness_resizing_header_reports_its_minimum_as_obstruction`,
`harness_resizing_header_without_a_maximum_prototype_takes_its_child_intrinsic_extent`,
`harness_child_sized_header_keeps_its_measured_extents_over_a_stand_in` (a failing pinned child,
minimum prototype and maximum prototype, each after a measured layout and from the first; a
maximum prototype that grows while the minimum fails; a failing resizing child; a refused
intrinsic, the poisoned child's answer after it, an infinite and then a healthy one; a child
that recovers from a panic under a narrower viewport; a descendant that stays poisoned),
`harness_child_sized_header_reports_whether_its_last_layout_measured` (a child's recoverable
error under either header, mismatched children, a wake that panics),
`harness_child_sized_header_publishes_its_extents_and_overlap` (both
headers, a scroll that changes no value, a preceding pinned sliver, a child longer than the room
after the overlap, a parent whose overlap passes the remaining paint extent),
`harness_a_header_frame_is_delivered_until_a_wake_returns` (with a wake that replaces itself and
replaced wakes that read the record as they drop),
`harness_resizing_header_refuses_children_that_differ_from_its_prototype_flags`,
`harness_a_pinned_header_in_a_group_leaves_with_its_group`,
`harness_two_pinned_headers_in_one_group_stack`,
`harness_a_pinned_header_in_a_cross_axis_group_sits_below_a_preceding_pinned_sliver`. The shared
row `harness_resizing_header_hits_and_publishes_a_child_only_where_it_paints` is in `shown.rs`;
both types have rows in `configuration.rs` and in its `LAYOUT_FACTS`; the unit test
`the_flagged_count_is_accepted_and_a_mismatch_states_both_up_to_three` reads the error's wording;
`an_obligation_is_owed_until_discharged` (`crates/flui-foundation/tests/commit.rs`) asserts a
take that finds nothing leaves the flag clear. Widget tests
(`crates/flui-widgets/tests/child_sized_header.rs`, over the scenario tester):
`a_header_child_rebuilds_when_content_scrolls_under_it`,
`a_scroll_that_changes_no_header_value_rebuilds_nothing` (against a plain sliver of the same
extent), `a_rebuilt_header_delivers_to_its_current_child`,
`a_resizing_header_follows_its_prototypes_through_a_rebuild`,
`a_pinned_header_is_read_where_it_is_painted` (alone and in a group),
`a_resizing_header_prototype_takes_no_focus_and_runs_no_ticker`,
`a_resizing_header_prototype_reads_the_frame_of_its_header`,
`a_header_removed_before_its_rebuild_rebuilds_nothing`.

`cargo fmt --all` and `cargo clippy --locked -p flui-foundation -p flui-objects -p flui-widgets
--all-targets -- -D warnings`: clean. `cargo test --locked --no-fail-fast -p flui-foundation -p
flui-objects -p flui-widgets`: `flui-foundation` 39 unit, 103 `foundation_it`, 5 heap-counting,
3 inspect-allocation and 144 and 12 doc tests passed; `flui-objects` 15 unit, 55 harness (1
ignored), 19 and 2 doc tests passed; `flui-widgets` 35 unit, 2 `image`, 1 nested-scroll, 26
perf, 1 routable, 262 `widgets_it` and 73 and 3 doc tests passed. `tools/prose-check.sh
origin/main` prints nothing. Heli, nextest and cargo-gamma were not installed, so plain cargo
ran.

Each changed line was mutated by hand, one at a time, and the tests rerun. Caught in the render
objects: the child count dropping the child, the count check removed, the minimum prototype
ignored, the maximum prototype read at the wrong index or ignored for the intrinsic, the
intrinsic axis swapped on either axis, the maximum not raised to the minimum, the child not
shrinking, the shrink floor removed, the resizing scroll extent and obstruction taken from the
child, the resizing child not positioned or not shown, the room ignoring the overlap, the room
floor removed, the paint not capped by the room, the layout extent not capped by the paint or
ignoring the scroll offset, the paint origin zero, the maximum paint extent equal to the paint
extent, no obstruction, no cache extent or the paint extent as the cache, the resizing cache
taken from the maximum or zero, no visual overflow, scrolled under ignoring the overlap or the
scroll offset, the main-axis extent read on the other axis, the pinned child not positioned at
the scroll offset, the pinned header painting or hitting nothing, the pinned header or the
resizing one recording the wrong extents, the record never owing or owing on every layout, the
delivery not discharged, the replaced wake dropped under the record's borrow, the wake run under
it, `set_prototypes` always asking for layout or keeping the old flags, the inspected fields
swapped, the resizing header publishing every child, hitting nothing or painting nothing; for
stand-ins, a stand-in taken as a measure, a write over a stand-in for either header or for
either prototype alone, no kept minimum or maximum, the kept extents mixed with a fresh measure
of the other or swapped, a stand-in before any measured layout taken as other than zero for the
pinned header or for either resizing extent, the pinned header's childless guard removed, the
intrinsic trusted without its finiteness, without the degradation seen after it or without the
child's last layout, the child's last layout recorded as healthy always or never, or as broken
before the first, a stand-in resizing child taking zero, `measured` ignoring either extent; for
the facts, `measured` not cleared when either header's layout starts, cleared after the count
check, or set after the wake runs; the count check always or never refusing, its call passing
the flagged count or a constant or ignoring the result, the found count capped at three, and
each `inspect_layout` field left out. Caught in the
widgets: `update_should_notify` always false and always true, `of` reading nothing, the scope
handing down no layout, no wake installed, a wake that schedules no rebuild or rebuilds with
another reason (read from the frame report), each render view writing another record, either
child outside the frame, the update setting no flags, the flags swapped, the prototypes visited
maximum first, either prototype builder ignored, a prototype without `ExcludeFocus`, without the
disabled `TickerMode` or outside the header's frame. In `flui-foundation`, `take` with
`then_some` again. Equivalent: the prototypes `create_render_object` passes, since the element
runs `update_render_object` after it on the first build too. A clamp of the shrink and a cap of
the layout extent at the child's extent could not be shown by any mutation and were removed,
as was the guard on positioning the pinned header's child, since positioning a missing child does
nothing.

### RC3

Built: `MaxPaintRect` (`crates/flui-objects/src/sliver/max_paint_rect.rs`, crate-private), the
rectangle of Flutter 3.50.1's `getMaxPaintRect`, and `RenderSliverClip<S>`
(`crates/flui-objects/src/sliver/sliver_clip.rs`) with the aliases `RenderSliverClipRect` and
`RenderSliverClipRRect`, `ClipOverlapBehavior` (`None`, `FollowEdge` by default,
`PreserveShape`) and the sealed `SliverClipGeometry`, implemented for `Rect` and `RRect`. The
widgets `SliverClipRect` and `SliverClipRRect` (`crates/flui-widgets/src/scroll/sliver_clip.rs`)
are exported with the enum in the prelude. The clip is a pass-through sliver
(`pass_through::lay_out_child`, `hit_test_child`): its layout commits one record, `ShownClip`,
the shape over the maximum paint rectangle moved by `getClipOriginForOverlap` and the
`SliverFrame` its hit test reads, cleared when a layout starts. A layout that returns an error leaves the record
empty, so nothing is painted, hit or published; a child the walk replaces with a stand-in (a
panic, or an error the walk does not hand back) is clipped over the stand-in geometry, an empty
shape in the pass that fails, and shown as the pipeline serves it once poisoned. At `Clip::None`
the semantics walk publishes that child in the failing pass, recorded under the entry "A lazy
sliver whose child's layout fails is hit and published before it is painted" of
`docs/gaps.md`. `SliverFrame::new` (`crates/flui-objects/src/shown.rs`) builds the frame from the
constraints and the committed geometry. The rectangle clips with `Clip::HardEdge` and the rounded
one with `Clip::AntiAlias` by default; `Clip::None` paints and hits the child unclipped and
reports no clip to the semantics and input-region walks. `RenderSliverClip` joins the export
guard's exclusion list, both aliases have `configuration.rs` rows and `LAYOUT_FACTS`, and both
join the pass-through tables of `sliver_pass_through.rs` (twelve passing proxies, eleven
childless). The crate's `ARCHITECTURE.md` states the clip's record.

Decisions the design left open, taken here:

- `SliverClipGeometry` is a sealed trait of the sliver module, not built on the `ClipGeometry`
  of `proxy/clip.rs` the design named: a sliver clip needs the shape's bounds, a copy moved to
  new bounds and the extent between its corners under each behaviour, which the box clips' trait
  has none of, and `proxy` imports `sliver`, so a sliver module that imported `proxy` would make
  the crate's top-level modules a cycle (ADR-0081 §5). The trait gives the shape's containment
  and its paint clip itself.
- The record is a third shown record, `ShownClip`, beside the render object, not a
  `SliverParts`: one child under one shape, which a part holds only as a rectangle. The keeper
  guard (`every_keeper_of_a_shown_record_runs_the_shared_row`) names it beside `OverflowClip`
  and `SliverParts`, and the rounded clip runs the shared row under a pinned header
  (`harness_sliver_clip_hits_and_publishes_a_child_only_where_it_paints`); the row's reader of
  painted clips takes a rounded clip layer with square corners as its rectangle.
- The object reports the moved shape's bounds to the walks, not Flutter's `getMaxPaintRect`
  alone; the viewport cuts the walks at the overlap whichever it reports, so the region and
  semantics rows hold for every behaviour.
- `PreserveShape` measures what lies between the corners with the radii as drawn
  (`RRect::normalized`), where Flutter uses the authored radii: radii longer than the shape
  across keep their fitted length.
- A shape that is not finite, from a corner radius or from a cross axis a parent hands on
  unbounded (the constraints accept one), is refused: the record keeps the frame and no shape,
  no clip is reported, and while the behaviour clips the child is not painted, hit or
  published; at `Clip::None`, which reads no shape, the child is shown whole. A negative radius
  is a square corner, as Flutter's `BorderRadius.toRRect` makes it. A maximum paint extent that
  is infinite takes `scroll_offset + cache_extent + cache_origin`, so the rectangle is finite.
- The moved edge stops at the opposite edge: a child whose maximum paint extent is shorter than
  half its scroll extent (a fill-remaining sliver reports its paint extent as its maximum),
  scrolled past twice that extent, leaves an empty shape, where Flutter's formula inverts it.
- An obstruction longer than the scroll extent leaves the rectangle's leading edge at zero,
  where Flutter's `clampDouble` asserts; a negative overlap (a preceding sliver that lays out
  more than it paints, which the commit warns about, as a persistent header's child sized below
  its extent does) leaves the clip's leading edge at the sliver's own, as Flutter's
  `max(0, overlap)` does.
- The lower bound of the origin is written `-flexible`; Flutter's `-min(flexible,
  scroll_offset)` gives the same origin, since where they differ the unclamped value is above
  both.
- No custom clipper: the shape is the maximum paint rectangle or a rounded one over it.

Tests: the family file `crates/flui-objects/tests/harness/sliver_clip.rs`, each row over the four
axis directions: `harness_sliver_clip_rect_follows_the_pinned_edge` (the three behaviours at four
offsets behind a pinned header, read in the clip layer, the reported clip, the input region, the
semantics rectangle and hits; a pinned header inside a rectangle clip and inside a rounded one
under `PreserveShape`, alone and preceded; an obstruction longer than the scroll extent, a
negative overlap and a moved edge that would pass the opposite one, from a test double that
reports fixed geometry), `harness_sliver_clip_rrect_preserves_its_shape_under_an_overlap`
(circular and elliptical radii fitted across; corners of different radii; a clip scrolled past
twice what lies between its corners; a negative radius; the setters' impacts on a mounted clip),
`harness_sliver_clip_rejects_a_hit_outside_the_clip` (a rounded corner in both growth
directions, the behaviour each clip layer carries, the line an empty clip leaves, a hit on and
past a clip's main-axis end, an error the walk hands back, an error it turns into a stand-in and
a panic, at a hard edge and at `Clip::None`, over the failing pass and a later one,
`Clip::None` painting and hitting the child and reporting nothing, the defaults and the impacts
of a clip change), `harness_sliver_clip_of_an_unbounded_child_is_finite` (a non-finite radius
at a clipping behaviour and at `Clip::None`, and either shape under a parent double that hands
on an infinite cross axis, at a hard edge, an anti-aliased one and `Clip::None`),
`harness_sliver_clip_under_a_narrowed_cross_axis_takes_the_narrow_extent`, and in
`tests/harness/shown.rs` the shared row
`harness_sliver_clip_hits_and_publishes_a_child_only_where_it_paints` (the rounded clip under
a pinned header in a viewport that clips nothing, alone and under a scrollable, its early exit a
radius that is not finite), which the keeper guard fails without. Widget tests
(`crates/flui-widgets/tests/sliver_clip.rs`, on `flui_testing::scenario::Tester`):
`a_pinned_header_keeps_a_following_clip_at_its_edge` (a pinned `SliverPersistentHeader` and the
child-sized `PinnedHeaderSliver` of RC10 in one table, a rectangle and a rounded clip, at three
offsets), `a_sliver_clip_widget_configures_its_render_object` (built, updated, the defaults) and
`a_sliver_clip_widget_update_reaches_the_shape_it_draws` (a new overlap behaviour alone and new
radii alone move the clip's edge, and a clip behaviour alone takes the clip layer away). The
readback rows (`tests/sliver_clip_readback.rs`, the facade, `#[ignore]`d for a GPU adapter) ran
on lavapipe with one test thread, over both shapes at a hard and an anti-aliased edge and the
boxes at `Clip::None`: `adjacent_clipped_slivers_leave_no_seam_at_a_whole_pixel_offset` (the
table `sliver_clip_readbacks`) passes and joins the readback filters of CI and of the nightly
platforms (Direct3D 12 on WARP, Metal), and both tables join the `gpu-readback` group of
`.config/nextest.toml`;
`adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset` (the table
`sliver_clip_seam_readbacks`) shows a seam: the edge row at 7.75 device pixels reads
`[221, 0, 34]` for the boxes, `[215, 0, 40]` under hard-edged clips and `[165, 0, 90]` under
anti-aliased ones, each figure the same for a rectangle and a rounded rectangle, where
`[255, 0, 0]` is asked. The object is unchanged; the seam is listed in `docs/gaps.md`
([gaps](../../../gaps.md#adjacent-slivers-at-a-fractional-scroll-offset-leave-a-seam)) under
ADR-0098 §6 with the row as its evidence, the readback filters leave that table out until it
passes, and the runs owed on device GPUs are the row
`adjacent-clipped-slivers-at-a-fractional-offset` of `crates/flui-native/platform-parity.toml`,
restated into `docs/platform-parity.md`. R3's row cites flutter/flutter#166822 with a dagger;
GitHub could not be reached from this session (403), so the thread was not read and the row is
left as it was.

Files outside the task's list: `crates/flui-objects/src/shown.rs` (`SliverFrame::new`, and the
module documentation naming the third record), the module documentation of
`sliver/pass_through.rs`, `tests/harness/sliver_pass_through.rs`,
`tests/harness/configuration.rs`, `tests/harness/shown.rs` (the guard's record list, the shared
row's reader of rounded clip layers, the clip's keeper), `tests/render_object_harness.rs`, the
crate's `ARCHITECTURE.md`, the facade's `tests/main.rs`, `docs/gaps.md`, the parity files, the
parity renderer (`crates/flui-native/src/testing/parity.rs`), the readback filters of
`.github/workflows/ci.yml`, `.github/workflows/nightly-platforms.yml` and `.config/nextest.toml`
and their copy in `docs/testing.md`; the W4 record of [design-parity.md](design-parity.md),
rewritten to the trait and the origin rule built, the record of "The shown answer" in
[design.md](design.md) and the guard it names, and R3's rectangle in
[requirements.md](requirements.md), which named the scroll extent where the rule and the code
take the maximum paint extent; and the gallery page of both widgets
(`examples/gallery/src/pages/widgets/scroll/sliver_clip.rs`), which ADR-0409 §3 asks of a new
view, each story opened at a scroll offset where its behaviour differs from the others':
`cargo clippy --locked -p flui-gallery --all-targets -- -D warnings` is clean and `cargo test
--locked -p flui-gallery` passed, its coverage test failing with the page taken out.

`cargo fmt --all` and `cargo clippy --locked -p flui-objects -p flui-widgets --all-targets -- -D
warnings`, and `cargo clippy --locked -p flui --no-default-features --test facade_it -- -D
warnings` for the readback: clean. `cargo test --locked --no-fail-fast -p flui-objects -p
flui-widgets`: `flui-objects` 15 unit, 57 harness (1 ignored), 19 and 2 doc tests passed;
`flui-widgets` 35 unit, 2 `image`, 1 nested-scroll, 26 perf, 1 routable, 267 `widgets_it` and
73 and 3 doc tests passed. The facade's readbacks ran with `WGPU_BACKEND=vulkan cargo test
--locked -p flui --no-default-features --test facade_it sliver_clip_readback -- --ignored
--test-threads=1`: `sliver_clip_readbacks` passed and `sliver_clip_seam_readbacks` failed as
recorded above. Nextest is not installed, so the filters of the CI steps and of the
`gpu-readback` group were not run here. `cargo test --locked -p flui-native parity` passed (`parity_document_matches_its_source`,
`absent_positions_claim_no_support`), and `cargo clippy --locked -p flui-native --all-targets --
-D warnings` is clean. `tools/prose-check.sh origin/main` prints nothing: the parity renderer
(`crates/flui-native/src/testing/parity.rs`) writes the en dash for a position with nothing to
claim and a colon after a row's feature in its run evidence, so the rendered document holds no
long dash. Heli, nextest and cargo-gamma were not installed, so plain cargo ran.

Each changed line was mutated by hand, one at a time, 73 mutants and the harness or the widget
tests rerun. Twelve survived the first run: for eight the cases above with the test double,
uneven corners, a clip scrolled past twice its middle, a rounded clip around a pinned header, the
empty clip's line, the reversed growth and `Clip::None`'s pictures were added, and a rerun
catches each; the other four are named at the end. Caught in the render objects: the
rectangle's inside extent on the other axis, the
rounded shape losing its radii when moved, `PreserveShape` never applied or measured with the
authored radii, the horizontal leading corner taken as the shorter and the vertical trailing
corners dropped, a non-finite radius accepted, each setter reporting an impact for an unchanged
value, keeping the old value, never or always crossing `Clip::None` for semantics, or asking only
for paint where a layout is due, `None` moving the shape or the other behaviours never moving
it, the obstruction ignored in or added to the flexible part, its floor removed, the lower bound
of the origin zero or removed, the origin not capped by the overlap or its floor removed, the far
edge measured the wrong way, each of the four directions not moved, the layout fact dropped, the
old record kept over a failed layout, `Clip::None` painting nothing or clipping, an empty shape
painted, the child painted without its clip, a hit passing without a record, clipped at
`Clip::None`, never clipped, passing on an empty clip's line, passing outside the shape or read
at the raw position, semantics visited always, a clip reported at `Clip::None` or never, either
default behaviour swapped; in the rectangle, the infinite branch dropping the cache origin or the
scroll offset or never taken, the leading edge not capped by the obstruction, its cap ignoring
the obstruction, its floor removed, the cross axis ignoring the geometry's claim, a horizontal
rectangle built as a vertical one, either reversed direction not flipped; in the frame, a zero
paint extent and a forward growth for every sliver. Caught in the widgets: the configuration
dropping the overlap or the clip behaviour, the rounded update dropping the radius, either
default swapped, the default overlap `None`, and either builder ignored. Equivalent: the
configuration `create_render_object` passes, for both widgets, since the element pushes it with
`update_render_object` on the first build too (`push_config` in
`crates/flui-view/src/element/behavior.rs`). Removed: the zero-geometry case of `MaxPaintRect`,
since zero geometry has no length and its rectangle is empty without it, and Flutter's
`-min(flexible, scroll_offset)` bound, written `-flexible` as above.

The review's fixes were mutated by hand in the same way, 17 mutants. Caught: a negative radius
kept, on both axes and on either one; each of the four moved edges allowed past the opposite one;
an empty shape painted; a hit passing on an empty shape or without a shape; semantics refused at
`Clip::None` or visited always; in the widgets, the configuration dropping the clip's or the
overlap's impact, the rounded update dropping the radius's impact or the radius. Equivalent: the
negative-radius clamp taken at zero as well (`<=`), since a radius of 0 or -0.0 draws the same
square corner. The GPU readback rows were not mutated: the whole-pixel row passes on lavapipe and
the fractional row fails in every case, the control's included.

The second review's fixes were mutated by hand in the same way, 8 mutants, each caught: the
rectangle taken as finite always and the rounded one without its rectangle's finiteness (by the
infinite cross axis cases); the rectangle containing every point, the rounded one containing by
its bounds, either paint clip at a hard edge whatever the behaviour, the rounded one painted as
its bounds, and a hit that skips containment (by the clip's rows, the last also by the shared
row). The keeper guard was seen failing for `RenderSliverClip` with `ShownClip` in its list and
no call of the shared row.

### RC4

Built: `RenderDecoratedSliver` (`crates/flui-objects/src/sliver/sliver_decorated.rs`), a
pass-through sliver (`pass_through::lay_out_child`, `hit_test_child`) that keeps one value from
its layout, the rectangle its `BoxDecoration` covers: RC3's `MaxPaintRect` of the constraints
and the child's geometry, emptied when a layout starts and written once the geometry is in hand.
It paints the decoration over that rectangle before the child (`DecorationPosition::Background`,
the default) or after it (`Foreground`), and the setters ask for a repaint only when the value
changes. The widget `DecoratedSliver` (`crates/flui-widgets/src/scroll/decorated_sliver.rs`)
takes a decoration in `new` and its sliver through `.child(..)`, since the child is optional as
on `DecoratedBox` and `SliverOpacity` (without one the sliver takes no space), and
`.foreground()` moves the decoration in front; it is exported from `flui_widgets` and its
prelude. The object has no getters: the configuration line and the draws read what it holds. The object has a `configuration.rs` row and the
`LAYOUT_FACTS` entry `decoration_rect`, joins the pass-through tables of `sliver_pass_through.rs`
(thirteen passing proxies, twelve childless) and has a coverage-map row. The crate's
`ARCHITECTURE.md` states the rule ("A decorated sliver covers its maximum paint rectangle"),
and the gallery page `examples/gallery/src/pages/widgets/scroll/decorated_sliver.rs` shows the
widget in four stories (rounded corners scrolled past the start, the foreground, around a pinned
header, a shadow at `Clip::HardEdge` and at `Clip::None`).

Decisions the design left open, taken here:

- `DecorationPosition` moved from `proxy/decorated_box.rs` to a module of its own,
  `crates/flui-objects/src/decoration_position.rs`, re-exported at the crate root as before:
  `proxy` imports `sliver`, so a sliver module that imported `proxy` would make the crate's
  top-level modules a cycle (ADR-0081 §5). The public path `flui_objects::DecorationPosition` is
  unchanged.
- No anti-alias switch: the decoration's background is always anti-aliased. The switch
  `RenderDecoratedBox` keeps exists for `ColoredBox`, which has no sliver form.
- The widget names the position with `.foreground()` and no `position(..)` builder, since there
  are two positions and the background is the default.
- The decoration takes no hit of its own, as in Flutter and unlike `RenderDecoratedBox`: a point
  on the decoration that misses the child misses the sliver.
- A rectangle that is not finite (a cross axis a parent hands on unbounded, which the
  constraints accept) is not kept: the child is painted without the decoration. A maximum paint
  extent that is infinite takes `scroll_offset + cache_extent + cache_origin` through
  `MaxPaintRect`, so a decoration around endless content is finite.
- No counterpart of Flutter's `BoxPainter` or `ImageConfiguration`: `BoxDecoration::paint` keeps
  no state between paints and a `DecorationImage` holds a decoded image, so nothing is created
  per decoration or left to dispose. What the brief's "painter disposed when the decoration
  changes" asks is held by the replacement case of
  `harness_decorated_sliver_paints_where_its_position_says`: a colour replaced by an image draws
  no fill and draws the image over the same rectangle.
- A box shadow is cut by the viewport's clip, and the object adds no clip of its own. The
  viewport clips only while its content overflows (`has_visual_overflow`), so R4's fourth bullet
  and W5 of [design-parity.md](design-parity.md) were rewritten to say so: content that fits is
  not clipped, at either clip behaviour.
- The rectangle and the clip's shape are placed by the pass's own constraints, always. The walk
  serves a layout-poisoned node the geometry it last committed under the constraints its failed
  layout ran under (under any constraints when only an intrinsic query of a box failed), and a
  served sliver child paints what its last layout placed, so after a scroll the decoration or
  clip and the content part. The sliver layout context cannot say which child geometry it
  served (only `measure_box_child` has a typed answer, for a box child), and
  `descendant_layout_degraded` is set as well by a child laid out again over a failing
  descendant, which a stale placement would misplace at a new width, direction or offset. A
  record that guessed the served pass from the order of events and the geometry was tried and
  dropped: every guard it took misread some order (a fresh layout at another offset after an
  adapter's zero stand-in, a retry under changed constraints, the overlap of the current pass).
  The mismatch over a served child is the entry "A sliver clip or decoration over a served
  sliver child is placed by the serving pass" of `docs/gaps.md`, which closes when the walk
  reports a served geometry with its constraints.
- `MaxPaintRect` writes its leading edge `0.0 - leading`, so a sliver at rest starts at 0 and
  not at -0.0, which the layout fact printed as `-0`; the rectangle compares equal either way.
- R4's flutter/flutter#179801 row cites the test of Flutter's master branch
  (`packages/flutter/test/widgets/decorated_sliver_test.dart`); the pull request thread could
  not be read from this session (403).

Tests: the family file `crates/flui-objects/tests/harness/sliver_decorated.rs`, each row over
the four axis directions: `harness_decorated_sliver_covers_its_whole_scroll_extent` (at three
offsets, 0, 30 and 150, the fill is the whole content and anti-aliased, a linear gradient's ends
lie at the content's real ends, a box shadow is cast by the whole rectangle inflated by its
spread, an image is fitted into it; at 0 the layout fact starts the rectangle at 0, not at -0;
a child that claims a narrower cross axis, and a `SliverMainAxisGroup` child covered as one),
`harness_decorated_sliver_over_an_unbounded_list_is_finite` (endless content covered as far as
the cache reaches; under a parent double that hands on an infinite cross axis the layout fact
reads `decoration_rect=none`, no decoration is drawn and the child is painted),
`harness_decorated_sliver_paints_nothing_when_its_child_is_invisible` (a child scrolled past,
one after the viewport that the cache reaches, one of zero extent, no child),
`harness_decorated_sliver_rounds_its_real_ends_not_the_visible_slice` (a rounded rectangle of
radius 10 drawn over the whole content, partly scrolled off, and a border's outer edge, for
flutter/flutter#107498), `harness_decorated_sliver_around_a_pinned_child_follows_it` (a
child-sized `RenderPinnedHeaderSliver` and a stretching `RenderSliverPinnedPersistentHeader` at
-20, 0, 60 and 250 pixels: the decoration covers the header box as painted, overscrolled
included, and the header is hit, for flutter/flutter#179801),
`harness_decorated_sliver_paints_where_its_position_says` (the paint order at each position, the
setters' impacts on a mounted sliver, the colour replaced by an image, a point on the decoration
over a child that takes no hit misses the sliver while one over a child that takes it hits, and
the configuration lines of both positions), and
`harness_decorated_sliver_covers_what_a_failing_child_paints` (a box under the child fails at
scroll offset 30 with a recoverable error, which ends the pass with the layout fact reading
`decoration_rect=none` until a layout succeeds, and with an unrecoverable error and a panic,
which draw no decoration in the pass that fails and the whole content once a later pass serves
the poisoned box; and a `FailingSliver` child that lays out at 30, fails at 120 and is served at
120, over which the decoration covers from -120, placed by the serving pass, while the child
paints its content from -30: the served mismatch `docs/gaps.md` names, pinned here). The clip's
`harness_sliver_clip_rejects_a_hit_outside_the_clip` gained the served case: over the same child
a point 50 along hits it, and one 90 along, past the end of the clip built at 120, misses it.
With the stale placement of 4e0f5f71 restored, both served cases fail.
`harness_decorated_sliver_follows_the_constraints_over_a_degraded_child` and
`harness_sliver_clip_follows_the_constraints_over_a_degraded_child` (the clip at
`ClipOverlapBehavior::None`, read as the clip it reports to the walks) place the rectangle where
the child lays out in passes a stand-in reached and that hand back a geometry equal to an earlier
one: a box under an overflow box under a sliver adapter keeps failing while a cross-axis limit
widens from 40 to 60 (the rectangle is 60 across); an adapter's poisoned box child, 1000 long,
is served while the viewport scrolls from 300 to 400 and 500 (the rectangle starts at -500); a
`FailingSliver` that fails once and lays out again as the limit widens, its box child failing
(60 across); and that sliver laid out again as the viewport's axis direction reverses and as the
viewport's center moves past it, each compared with the layout line of the same tree mounted
healthy in that state. The first case fails with the reuse by geometry 9cb9d47c had, for both
slivers. The axis helpers, `FailingBox`, `Failure`, `FailingSliver`, `EndlessSliver`,
`UnboundedCrossAxisSliver`, the served run (`served_from_another_offset`), the degraded runs
(`degraded_child_run`, `flipped_child_runs`) and `layout_line` live in
`tests/harness/sliver_testing.rs`, which both families and `harness/varied_extent.rs` import.
Widget tests (`crates/flui-widgets/tests/decorated_sliver.rs`, a
module of `widgets_it`, on `flui_testing::scenario::Tester`):
`a_decorated_slivers_shadow_is_cut_by_the_viewport_clip` (content 1000 long scrolled to 100
pushes one `ClipRect` at `Clip::HardEdge` and none at `Clip::None`, content 200 long pushes none
at either, and the shadow is the whole content inflated by its spread in each case),
`a_decorated_sliver_widget_configures_its_render_object` (built, updated to a new decoration in
front, moved back, with the paint order read each time) and
`a_decorated_sliver_without_a_child_takes_no_space` (the sliver after it starts at the top and
no decoration is drawn; given the child, the decoration is drawn behind it). RC3's readback tables
(`tests/sliver_clip_readback.rs`, the facade) gained a sixth case, two decorated slivers whose
red decorations meet at the edge. On lavapipe with one test thread
(`WGPU_BACKEND=vulkan cargo test --locked -p flui --no-default-features --test facade_it
sliver_clip_readback -- --ignored --test-threads=1`) `sliver_clip_readbacks` passes with it and
`sliver_clip_seam_readbacks` fails as RC3 recorded, the decorated case reading `[221, 0, 34]` on
the edge row, the figure of the boxes alone (flutter/flutter#166822). The object is unchanged:
the entry "Adjacent slivers at a fractional scroll offset leave a seam" of `docs/gaps.md` and the
row `adjacent-clipped-slivers-at-a-fractional-offset` of `crates/flui-native/platform-parity.toml`
name the decorated sliver, and `docs/platform-parity.md` was restated from it.

Files outside the task's list: `crates/flui-objects/src/decoration_position.rs` (new),
`src/lib.rs`, `proxy/decorated_box.rs` and `proxy/animated_decorated_box.rs` (the enum's move),
`sliver/mod.rs`, the module documentation of `sliver/pass_through.rs` and of
`sliver/max_paint_rect.rs` and its leading edge, `sliver/sliver_clip.rs` (its module
documentation on a served geometry), `tests/harness/sliver_testing.rs` (new: the axis helpers and
doubles of the clip's rows moved out for both families, `FailingSliver`'s box child, the served
and degraded runs), `tests/harness/sliver_clip.rs` (the served case of its hit row and its
degraded row), `tests/harness/varied_extent.rs` (its import), `tests/harness/configuration.rs`,
`tests/harness/sliver_pass_through.rs`, `tests/render_object_harness.rs`, the crate's
`ARCHITECTURE.md`; `crates/flui-widgets/src/scroll/mod.rs`, `src/lib.rs`, `tests/main.rs`,
`tests/decorated_sliver.rs`; the gallery page and `examples/gallery/src/pages/widgets/scroll/mod.rs`
(merged with `main`'s new page, both listed);
the facade's `tests/sliver_clip_readback.rs`; `docs/gaps.md`, the parity files; W5 of
[design-parity.md](design-parity.md) and R4 of [requirements.md](requirements.md); and
`changelog.d/render-coverage-rc4.md`.

`cargo fmt --all`; `cargo clippy --locked -p flui-objects -p flui-widgets -p flui-gallery
--all-targets -- -D warnings` and `cargo clippy --locked -p flui --no-default-features --test
facade_it -- -D warnings`: clean. `cargo test --locked --no-fail-fast -p flui-objects -p
flui-widgets -p flui-gallery` on the merge with `main` a1e1d0c0: `flui-objects` 16 unit, 63
harness (1 ignored), 20 and 2 doc tests passed; `flui-widgets` 35 unit, 3 `image`, 3
`image_async`, 4 `image_network`, 1 nested-scroll, 30 perf, 1 routable, 290 `widgets_it` and 73
and 3 doc tests passed; `flui-gallery` 22 `gallery_it` passed. `facade_it`, built by `cargo
test --locked -p flui --no-default-features --test facade_it --no-run` and run with
`CARGO_PROFILE_DEV_DEBUG=0`, which its consumer builds inherit, so they fit the shared disk:
13 passed (4 ignored).
`cargo test --locked -p flui-native parity` passed after the parity document was restated
(`FLUI_OVERWRITE=1`). `tools/prose-check.sh origin/main` prints nothing. Heli, nextest and
cargo-gamma were not installed, so plain cargo ran and the mutation run below was done by hand.

The changed lines of Rust that carry behaviour were mutated by hand, one at a time, 28 mutants
(21 in the render objects and `MaxPaintRect`, 7 in the widget), and the harness or the widget
tests rerun; the enum's move and the re-exports are held by the compiler. Caught in the render
object: `set_decoration` and `set_position` each reporting an impact for an unchanged value,
keeping the old value or asking for nothing on a change; `with_position` ignored; the
decoration never painted; its fill not anti-aliased; the configuration dropping the decoration
or the position; the layout fact dropped; a rectangle kept without its finiteness check; either
position painting in the other's order; a hit that never or always passes; the rectangle taken
from the paint extent instead of `MaxPaintRect`; `MaxPaintRect`'s leading edge written
`-leading` (by the layout fact at rest on the left-to-right axis); the rectangle not emptied
when a layout starts (by the recoverable case of
`harness_decorated_sliver_covers_what_a_failing_child_paints`); the placement by kept
constraints of 4e0f5f71 restored in both slivers (the served cases of that row and of
`harness_sliver_clip_rejects_a_hit_outside_the_clip`), and the reuse by geometry of 9cb9d47c (the
widened case of both degraded rows). That no paint reads the rectangle a failed layout emptied
rests on `FramePass::run_paint`, which refuses while layout work is queued, as the module
documentation says. Caught in the widget: the update dropping
the decoration or the position, `.foreground()` doing nothing and `.child(..)` dropping its
child. Not compiled: the update's impacts joined with `&`. Equivalent: the configuration
`create_render_object` passes (the position and the decoration), since the element pushes it
with `update_render_object` on the first build too (`push_config` in
`crates/flui-view/src/element/behavior.rs`). The GPU readback case was not mutated: the
whole-pixel table passes and the fractional one fails in every case, the boxes' included.

### RC35

Built: `crates/flui-objects/src/layout/leading_run.rs` holds the leading-run rule, by which
`RenderToolbarItems` takes its collapsed row (`row_len`) and `RenderWrap` splits its last run.
`RenderWrap` gains `max_runs`, the indicator (`with_indicator`, its last child), the room held
for it with its key (stated in `crates/flui-objects/ARCHITECTURE.md`, "A wrap stops after a
number of runs": the constraints, the direction, the spacing, `max_runs`, the number of children
and the main-axis sizes of the children the runs read; with the count the widget passes with
`set_indicator_count`, the room is the widest of the indicator now and the sizes last measured
for the other counts) and `WrapSplit`
(`crates/flui-objects/src/layout/wrap_split.rs`) with its wake. What a layout shows (the leading
children and the indicator) is the wrap's own record, cleared when a layout starts and written
once the walk accepts its size; paint, hit testing and `visits_child_for_semantics` read it. The
overflow answer (`OverflowClip::commit_shown`), the split and the room are written only when no
measure the runs read was a stand-in: the layout lays the children out in order with the
indicator right after the first child past the last run kept, reads `descendant_layout_degraded`
after each, and the runs read that prefix, so a hidden child after it that stays poisoned holds
nothing back. The split is written before what the wrap shows, the overflow answer and the room,
and runs its wake through `Obligation` with no borrow held, so a wake that panics fails the
layout with the wrap showing nothing and clipping, the split holding the new counts and the room
of the last measured layout, and a change written with no wake, or whose wake panicked, is
delivered by the next measured layout. The intrinsic main-axis sizes
leave the indicator out; the intrinsic cross-axis sizes split the last run by the indicator's
own size, and the dry layout and the dry baseline by the room kept. `Wrap`
(`crates/flui-widgets/src/wrap/`) gains `.max_runs(..)` and `.overflow_indicator(|hidden| ..)`;
the second turns it into `Wrap<C, OverflowIndicator>`, a stateful view whose `WrapSplitState`
installs the wake in `create_state` (a post-frame callback that requests the rebuild) and
builds each child, the indicator included, under `ExcludeFocus` and `TickerMode`, off while the
last measured layout hid it, matched by the child's own key when that key is not global. The
two records are rewritten: the module documentation of `toolbar_items.rs` and the mapping
decision "A toolbar row hides…" in `crates/flui-objects/ARCHITECTURE.md`, beside a new decision
"A wrap stops after a number of runs".

No frozen crate changed. Recorded in `docs/gaps.md`: a `Wrap` with `max_runs` and no indicator
stays stateless and never reads the split, so its hidden children stay in the focus order and
their tickers run (a Tab reached a hidden button, which keeps the offset (0, 0) and sorts first)
([gaps](../../../gaps.md#a-wrap-that-stops-without-an-indicator-leaves-its-hidden-children-in-the-focus-order));
a dry answer cached between a wrap's mark and its layout, or under an earlier layout's
constraints, keeps the room it was computed from, since `flui-rendering` clears a node's layout
cache only when the node is marked
([gaps](../../../gaps.md#a-wraps-dry-query-answered-before-its-layout-keeps-the-room-that-layout-replaced));
a wrap whose child recovers below a relayout boundary keeps the split of the pass before the
failure
([gaps](../../../gaps.md#a-layout-that-recovers-below-a-relayout-boundary-leaves-the-nodes-above-it-degraded));
and a wrap commits what it shows from a pass whose child failed, which the hit and semantics
walks reach before paint, and while a child its runs read stays poisoned what it shows follows
each layout while the split, and the focus and ticker exclusion the widget builds from it, keep
the last measured pass
([gaps](../../../gaps.md#a-lazy-sliver-whose-childs-layout-fails-is-hit-and-published-before-it-is-painted)).

Decisions the spec left open: the wake runs on a change of either count, not the hidden count
alone, since the rebuild also decides each child's focus and ticker exclusion, which follows the
shown count where the hidden count stays (a shown child removed); the shown record is the
wrap's own `Shown`, since `SliverParts` is a sliver's record; what a layout shows is written from
a degraded pass too (its children are where that pass put them), while the split and the room
are not; a run with no room for a child beside the indicator holds the indicator alone, as the
leading-run rule allows a run of zero, which the toolbar then raises to one; a layout that fails
shows nothing until one succeeds, where the wrap painted every child before; the minimum
intrinsic main-axis size leaves the indicator out as the maximum does, so the minimum is never
above the maximum; `set_indicator` was not added, since no production path changes the flag; the
R22 pitfalls and W22 cite Compose's `FlowRowOverflow` documentation. A replaced indicator is told
from a relabelled one by the hidden count the widget built it with (`set_indicator_count`, which
lays the wrap out again when the count changes, so an indicator whose size a relabel kept is
measured for the new count): comparing the indicator builder by identity would start the room
again on every rebuild of the wrap's parent, which builds a new closure each time, and a label
that settles under one room could then flip each frame. A wrap built without a count takes every
indicator size as one for a new count. With a count the room is the widest of the indicator now
and the sizes last measured for the other counts, not a room started again whenever a count
measures another size: an indicator that resizes at one count (an animated label) then moves only
that count's entry, and the entry a count left when the split moved past it holds the split
there, where a restart followed the resizing indicator back across the split for as long as it
resized. The price is that a replaced indicator gives up the old one's room only as each count
is measured again. Zero, the count the widget builds the indicator with before the first layout,
keeps no size, since no layout that hides a child measures it again, and the room holds no floor
from it: a layout and the next under the same inputs then hold the same room, and a label that
narrows as more is hidden steps back once to the count before it, whose wider size the wrap then
keeps, and returns to settle. The split,
the overflow answer and the room read the same measures: the key holds the sizes the runs read
and no others, a layout whose runs leave nothing out keeps no room, and the leading-run rule is
handed the last run and the first child past it. A negative or non-finite spacing or run spacing
is taken as 0, the rule `RenderOverflowBar` already follows for its gaps (`layout/gap.rs`, moved
out of `overflow_bar.rs`), not a typed refusal: the crate takes a gap it cannot use as 0 and has
no refusing setter for one, and a wrap given a NaN or negative spacing published non-finite
offsets or children outside the extent its overflow is measured by before this task too.

Tests. `flui-objects` unit: `a_run_holds_what_fits_beside_the_reserve` (`leading_run.rs`); the
toolbar's `the_row_holds_what_fits_beside_the_button` and its harness rows are unchanged and
pass. Harness rows (`crates/flui-objects/tests/harness/wrap_overflow.rs`, the family
`family_wrap_overflow`): `harness_wrap_stops_after_its_maximum_runs`,
`harness_wrap_places_its_indicator_at_the_end_of_the_last_run`,
`harness_wrap_hides_its_indicator_when_everything_fits`,
`harness_wrap_reports_the_number_of_hidden_children`,
`harness_wrap_split_is_stable_when_the_indicator_changes_width`,
`harness_wrap_hidden_children_are_not_hit_or_published`,
`harness_wrap_without_a_maximum_lays_out_as_before`,
`harness_wrap_keeps_its_reserve_when_the_indicator_shrinks`,
`harness_wrap_drops_its_reserve_when_a_child_changes_size`,
`harness_wrap_keeps_its_split_over_a_stand_in`,
`harness_wrap_shows_nothing_after_a_layout_that_fails`; the shared row
`harness_wrap_that_stops_hits_and_publishes_a_child_only_where_it_paints` (`family_shown`); and
the layout fact `shown` in `what_a_layout_computes_is_a_fact_of_the_node`. Widget tests
(`crates/flui-widgets/tests/wrap_overflow.rs`, over the scenario tester):
`a_wrap_relabels_its_indicator_in_the_frame_after_the_count_changed`,
`a_wrap_whose_label_widens_settles`, `a_wrap_whose_label_narrows_when_more_is_hidden_settles`,
`a_wrap_whose_count_did_not_change_rebuilds_nothing`,
`a_wrap_without_an_indicator_schedules_nothing`,
`a_wrap_keeps_its_hidden_children_out_of_focus`,
`a_wrap_keeps_an_indicator_out_of_focus_only_while_it_hides_it`,
`a_wrap_keeps_the_state_of_a_keyed_child_when_it_moves`, `a_wrap_hands_its_maximum_to_its_layout`,
`a_wrap_whose_indicator_is_replaced_holds_the_room_of_the_new_one`,
`a_wrap_rebuilt_with_the_same_count_lays_nothing_out`,
`a_wrap_whose_children_change_in_number_starts_its_room_again`.

`cargo fmt --all` and `cargo clippy --locked -p flui-objects -p flui-widgets -p flui-gallery
--all-targets -- -D warnings`: clean. `cargo test --locked --no-fail-fast -p flui-objects -p
flui-widgets -p flui-gallery`: `flui-objects` 16 unit, 57 harness (1 ignored), 19 and 2 doc tests
passed; `flui-widgets` 35 unit, 2 `image`, 1 nested-scroll, 26 perf, 1 routable, 276 `widgets_it`
and 73 and 3 doc tests passed; `flui-gallery` 14 `gallery_it` passed. `tools/prose-check.sh
origin/main` prints nothing. Heli, nextest and cargo-gamma were
not installed, so plain cargo ran and the changed lines were mutated by hand.

Each changed line that carries behaviour was mutated by hand, one at a time, and the tests
rerun. Caught in the leading-run rule: the whole-fit shortcut dropped, a run grown without its
spacing, no spacing before the room, the room ignored, the whole fit summed without spacing; in
the toolbar: no minimum of one, no cap at the item count, the button not held back. Caught in
`RenderWrap`: `Shown::contains` never taking the indicator or taking one leading slot more,
`placed` or `index_at` leaving the indicator out, `set_max_runs` not storing, no indicator index, the indicator counted
as an item, the runs never truncated or truncated to one run more, the last run not split, split
without spacing or competing from the first child, the indicator not placed, the shown count
taken from the start of the last run, the indicator not shown, the hidden count including the
indicator, `run_of` leaving the indicator out, adding no spacing or not maxing the cross extent;
each part of the room's key left out (the constraints, the direction, the spacing, the maximum,
the sizes before the indicator), the kept room not widened by the indicator or ignored, the room
recorded from the cross-axis sizes, no room in the layout or in the intrinsic cross-axis size; the
inspected `max_runs`, `shown`, `indicator_shown` and `reserve` left out; a refused size accepted,
the shown record not written or not cleared when a layout starts, a degraded pass taken as
measured, the room or the split not written, the split's counts swapped; paint skipping a shown
child or the indicator, semantics visiting every child, hit testing reaching no leading child,
the indicator counted in the intrinsic main-axis maximum or minimum. In `WrapSplit`: the wake
not stored, a change never owed or every write owed, the delivery not discharged. Caught in the
widgets: no wake installed, the hidden count read as zero, every child shown, one hidden child
shown, children excluded before the first layout, the indicator always shown, excluded while
shown or excluded before the first layout, a hidden child's tickers running, a hidden child taking
focus, a child's key not forwarded or a global key forwarded, the indicator flag not set, the
split not handed down, `max_runs` not set on update. Equivalent: `>` as `>=` in the leading-run
break and in the whole-fit check, which differ only at an overshoot exactly equal to the
tolerance; `max_runs` left out of `create_render_object`, since the element runs
`update_render_object` after it on the first build too (a wrap mounted with two runs hides its
sixth button in `a_wrap_keeps_its_hidden_children_out_of_focus` under that mutant).

The lines that decide which measures the runs read, the order of the commit and the indicator's
count were mutated the same way. Caught: the measured test taken from the whole pass, with `>`
for `>=`, or always true; the first stand-in never recorded or the measures not counted; the
first run counted twice; the runs past the maximum counted with `>=`; the indicator left out of
the measures the runs read, or not laid out when nothing is left over; a run grown without its
spacing; the split written from a refused size or from a stand-in; the overflow answer or the
room written from a stand-in; what the layout shows not written; the split written after the
other records (the wake that panics then leaves them written); `set_indicator_count` never or
always asking for layout;
`with_indicator_count` ignored; the widget passing no count on update or a count of zero; only
the first split owed (`a_wrap_relabels_its_indicator_in_the_frame_after_the_count_changed` and
`a_wrap_whose_label_widens_settles` now pin each frame). Equivalent: `<` for `<=` in the run
break, which differs only at an overshoot equal to the tolerance; without an indicator, the first
child left out dropped from the measures the runs read, since its stand-in is the zero size a
failed layout commits and a zero child that still starts a new run decides as its own size does;
the count left out of `create_render_object`, which
`update_render_object` sets on the first build too. The read of the walk's report before the
first child was removed: the probe counts from the node's own pass, so it is always false there.

The lines that hold the room and the split to the measures the runs read, keep a width for each
count and take a spacing as a gap were mutated the same way, and each fix was taken out whole.
Caught in the harness: the key reading every child before the indicator (the hidden chip's
stand-in and the hidden chip after the one the runs read); a room recorded when nothing is left
over (the indicator's stand-in when everything fits); the leading-run rule handed only the last
run's first child; the room started again whenever a count measures another width, the rule this
one replaced (the animated label then swings between five and six hidden without end); a count's
width not replaced; zero or a count above the children keeping a width; a floor kept from the
room held before any count's width (the first count after zero then holds 50 where the layout
after it holds 10, and the dry layout disagrees); the room taken as the narrowest width or from
the count's own width; the room kept without a count dropped; the indicator or the first child
past the runs left out of the measures the runs read; the spacing or the run spacing stored
unchecked by the builders or by `update_configuration`, and a gap that keeps a non-finite or a
negative value; the split, the room or the overflow answer not written while a hidden chip reads
its stand-in. Caught in the widgets: zero keeping a width
(`a_wrap_whose_indicator_is_replaced_holds_the_room_of_the_new_one`); the floor
(`a_wrap_whose_label_narrows_when_more_is_hidden_settles`); the number of children left out of
the key (`a_wrap_whose_children_change_in_number_starts_its_room_again`, which the harness cannot
build, since it does not change a node's children). Equivalent: the leading-run rule handed every
child to the end, since with the spacing and the room not negative it breaks at or before the
first child past the runs; a gap that keeps 0 as itself, which returns the same 0.

### RC11

Built: the floating state left `sliver_persistent_header.rs` for
`crates/flui-objects/src/sliver/floating_header_state.rs`: the private `FloatingHeaderState`
holds the effective scroll offset, the real offset of the last layout, the direction of the last
settle, the snap animation and the controller's layout subscription, and `SnapCommand`,
`SnapAction` and `FloatingHeaderSnapConfiguration` moved with it, at the same `flui_objects`
paths. `RenderSliverFloatingExtentHeader` keeps its public names and holds the state; its snap
start reads the state's offset and calls `snap_to`. `RenderSliverFloatingHeader` joins
`child_sized_header.rs` beside the pinned and resizing headers: it lays its child out under an
unbounded main axis, takes the child's extent as its scroll extent and maximum paint extent and
as the extent it hides at, keeps the last measured extent over a stand-in, writes a
`HeaderLayout` of zero and that extent to its `HeaderFrameRecord`, and reports no obstruction.
It paints from a positive overlap, so it returns below a preceding pinned sliver with its
child's trailing part showing, and at most the room after that overlap; a negative overlap (a
bouncing scroll view pulled past its start) is no paint origin, so at its place it moves with
the content. `FloatingHeaderSnapMode::Overlay` (the default) keeps the layout extent at what is
left of the header past the real offset, so it returns over the content; `Scroll` makes it the
paint extent, so it pushes the content. A settle snaps a partly shown header open when more than
half of it shows and to its hidden place otherwise, over its snap configuration (ease, 300 ms by
default), decided by the layout after the settle, which reads where the header shows once the
scroll's last steps are in; a hide snap whose child's extent changes ends where the header now
hides; a header shown whole, hidden or at its own place starts nothing, a stop halts a snap,
and a command runs once per epoch. The controller is given at creation and held for the
header's life; the header subscribes to it while attached. Its public setters are the snap mode,
the snap configuration and the snap command; the effective scroll offset is a layout fact
(`effective_scroll_offset` in the `Layout` record), not a getter.

In `flui-widgets`, `SliverFloatingHeader` (`.snap_mode(..)`, `.snap_configuration(..)`, whose
`FloatingHeaderSnapConfiguration` it re-exports) is a stateful view whose state
builds its snap controller on the subtree's frame registry in `create_state` and rebinds it in
`did_change_dependencies`, creates its `HeaderFrameState` there and follows the enclosing
scrollable through `SnapTrigger` (`scroll/snap_trigger.rs`), the trigger the floating
`SliverPersistentHeader` host shares; that host also builds its controller in `create_state`
now. The trigger depends on `ScrollPositionScope`, moves its activity listener when the position
changes, and stamps an epoch on each scroll edge before it schedules the rebuild that carries the
command to `update_render_object`. A scrollable's owners write its position's activity through
one `ScrollActivity` (`scroll/scroll_activity.rs`), which the scrollable's state holds: it
records the direction the user's input last moved the view in, and a run that carries a scroll
on reports that one (a spring at zero velocity after a lift at rest, a press that caught a run or
a key, and a run rebuilt for new extents, `ReleaseStart::Rebuild`). A scrollable that takes the
remainder of a nested scrollable's user scroll marks its position as scrolling, in the user's
direction (`take_remainder` in `scroll_owner.rs`), and one that takes a remainder of motion the
framework drives (`ScrollCause::SideEffect`) raises its activity and reports the direction it
recorded; a programmatic animation raises the activity through the owner
(`serve_controller_command`), not the controller; the settle the sequence owes it leaves an idle
fling controller alone, so the activity runs on into the settle's run, and ends it when no run
follows (`end_activity_at_rest`, which a drag's and a hold's end call too, before they resume a
panic). A key's, a wheel pulse's or a move's step that starts no run ends its activity after the
frame in the owner (`end_pulse_at_rest`, `ScrollActivity::end_after_frame`), only if the owner
serving the position then rests (`OwnerEnv::serving_rests` resolves the owner from the
scrollable's owner slot, the successor of one a rebuild replaced; `ScrollOwner::rests`: no
contact, no run, a fling controller that is not moving), and
the owner reads the scrollable's post-frame
capability from `OwnerEnv`, its one copy; it schedules the end before it resumes a panic. Every
activity write and every stop of the fling controller runs contained, and the start of a
release's run contains the snap policy, the physics, the simulation's first sample and the
`Drop` of a simulation a takeover left unused, so a panic in one comes to rest (or, for a listener, leaves the run going) and is resumed
after the activity ends. So a floating header above a nested list returns and snaps on a scroll
the list hands on at its start. The gallery page is
`examples/gallery/src/pages/widgets/scroll/sliver_floating_header.rs`
(`shows!(SliverFloatingHeader)`, a story per snap mode); `FloatingHeaderSnapConfiguration`,
`FloatingHeaderSnapMode` and `SliverFloatingHeaderState` are under `[widgets] support` in
`examples/gallery/coverage.toml`.

Decisions the spec left open: a settle snaps by the fraction shown (more than half opens,
exactly half hides), not by the direction of the scroll that ended, as the persistent floating
headers do; a header at its own place does not snap; the widget exposes the snap mode and the
snap configuration, not the controller; the floating header reports no obstruction; a
header in overscroll moves with the content; the nested-body return is served by the remainder,
so the header returns only once the nested list reaches its start (gap below).

Tests: `harness_floating_header_returns_by_the_distance_scrolled_back` (four axis directions,
both snap modes, a scroll back at its place that is not a reveal, a hidden child ending at the
paint origin, the record and `measured`, no child, the cache area),
`harness_floating_header_returns_under_a_preceding_pinned_sliver` (four axis directions, a child
shorter and longer than the room, both directions of scroll, at rest with no overlap),
`harness_floating_header_snaps_open_when_released_past_half` (past half, less than half,
exactly half, a stop, a refused epoch shown whole and partly shown, the snap after a stop starting
where it stopped, two real scrolls after a snap, the five cases that start nothing, the direction a
settle keeps, the controller asking an attached header for layout and a removed one for none, a
child that grows while the header snaps hidden, a settle delivered before the layout of the
scroll's last steps from hidden and from partly shown, a stop delivered before that layout),
the floating cases of the stand-in and measured-report rows (the latter with a wake that panics,
after which the next layout moves the header by its own scroll alone), its row in
`configuration.rs` and the catalog line; the rows
of `family_persistent_header` keep their cases. Widget tests in
`crates/flui-widgets/tests/sliver_floating_header.rs`:
`a_floating_header_shows_and_hides_on_scroll_direction` (both snap modes),
`a_floating_header_snaps_open_when_a_scroll_ends_past_half` (the default ease over 300 ms on the
window's frames, a drag that stops the snap, exactly half, the content kept in place under the
snap, a snap configuration on the first build and on a rebuild),
`a_floating_header_moves_with_the_content_pulled_past_the_start`,
`a_floating_header_follows_a_replaced_controller_and_frame_registry`,
`a_floating_header_returns_on_a_scroll_of_its_nested_body` (the list away from its start, at its
start, and both at their start, where the outer view hears no scroll),
`a_release_policy_that_panics_ends_the_scroll_it_was_to_settle` (a snap policy, a physics'
ballistic simulation, its boundary velocity and a simulation's first sample on the view's own
drag, a snap policy on the settle a nested remainder owes),
`an_activity_listener_that_panics_leaves_the_step_taken` (both edges of a nested remainder, a
key's step, a key that stops a fling, a reveal, each ending its scroll),
`a_nested_remainder_scrolls_the_outer_view_until_its_motion_ends` (a lift at speed that hands the
outer view a run, a snap policy that takes it over with a jump, a trackpad's momentum),
`a_spring_after_a_lift_at_rest_keeps_the_users_direction` (the view's own drag, the run rebuilt
for new extents, a nested remainder),
`a_press_that_catches_a_spring_and_lifts_springs_in_the_users_direction` (the catch and lift, a
listener that panics on the spring's rising edge, an owner replaced under the spring),
`a_step_that_starts_no_run_ends_its_scroll_after_its_frame_unless_a_run_follows` (a key and a
wheel pulse, each alone, with a run started from a post-frame callback ahead of its end and with
that run and a rebuild that replaces the owner in the step's frame, each logging one rise and one
end of the scroll),
`a_header_moved_into_a_scrolling_view_stops_the_snap_of_its_old_view`,
`a_key_pressed_during_a_drag_leaves_the_drag_scrolling`,
`a_header_moved_to_another_scroll_view_mid_drag_follows_only_its_scrolls` (a snapping
persistent header moved mid-drag into a view at rest, which snaps nothing until a scroll of its
own ends),
`a_nested_settle_handed_to_the_outer_view_reports_the_users_direction` (an inner snap settle
whose spring runs against the drag, handed to the outer view within the sequence) and
`a_floating_header_follows_only_the_scroll_view_it_is_in` (a keyed header moved to a viewport no
scrollable drives and back); the retirement cases of `a_release_taken_over_by_reentrant_code_still_ends_its_sequence`
in `nested_scroll.rs` (a physics, a rising-edge listener and a direction listener that take the
release over, with a simulation whose `Drop` panics) and its row
`a_drag_step_resumes_the_first_of_a_listener_and_a_participant_panic`, and the harness row
`harness_floating_persistent_header_settled_at_its_edge_starts_no_snap` in
`family_persistent_header` (shown whole, hidden at the maximum extent, partly shown, for both
floating persistent headers); the unit test
`exhausted_snap_epochs_never_reissue_a_command` moved to `snap_trigger.rs`.

Checks, plain cargo with `--locked` and `CARGO_PROFILE_DEV_DEBUG=0`, one at a time, after
`origin/main` at `9ee2042b` was merged: `cargo fmt --all`; `cargo clippy --locked --all-targets
-- -D warnings` for `-p flui-objects`, `-p flui-widgets` and `-p flui-gallery`, and `cargo
clippy --locked -p flui --no-default-features --test facade_it -- -D warnings`, all clean;
`cargo test --locked --no-fail-fast -p flui-objects`: lib 16, `render_object_harness` 63 (1
ignored, as on `main`), doc 20 and 2 compile-fail, all passed; `cargo test --locked
--no-fail-fast -p flui-widgets`: lib 35, `image` 3, `image_async` 3, `image_network` 4,
`nested_scroll_ui` 1, `perf` 30, `routable_ui` 1, `widgets_it` 309, doc 74 (27 ignored) and 3
compile-fail (1 ignored), all passed; `cargo test --locked --no-fail-fast -p flui-gallery`:
`gallery_it` 22 passed; `cargo test --locked -p flui --no-default-features --test facade_it`: 13
passed (4 ignored, needing a GPU adapter); `bash tools/prose-check.sh origin/main` prints nothing.

Mutation, by hand (cargo-gamma is not installed here), each mutant built and run alone. In
`flui-objects`, 48 mutants of the changed lines of `child_sized_header.rs` (the floating header's
geometry, settle, layout, inspection and attach), `floating_header_state.rs` and the persistent
headers' snap start, against `render_object_harness`: 29 caught at first. The tests added for the
survivors catch the layout extent left unclamped, the settle's hiding place without the last
offset, `>=` as `>` at it, a settle that starts a snap to where the header is, the settle's
direction not kept, the child placed at the whole effective offset, the inspected `scroll` mode,
an applied epoch admitted again, the epoch not recorded, the snap's value read on every layout,
and the clamp of the effective offset to the real one. `a_floating_header_moves_with_the_content_pulled_past_the_start`
catches the overlap taken whole as the paint origin; the widget snap tests catch the default snap
configuration left out and the persistent snap start removed. Equivalent: `detach` leaving the
subscription or the invalidation handle in place, since the handle's attachment epoch refuses a
mark after detach, `attach` replaces the listener and the drop closes it; the snap's marker not
seeded with `begin`, since `forward_from(0.0)` jumps the controller to zero, where the tween reads
`begin`. `harness_floating_persistent_header_settled_at_its_edge_starts_no_snap` catches `<=` as
`<` and `>=` as `>` at the edges of the persistent snap start, each of which starts a snap from
an edge to that edge.

In `flui-widgets`, 27 mutants of the state, the render view, the trigger, the remainder's
activity and the persistent host, against `widgets_it` filtered to `sliver_floating_header`,
`contracts::lazy_slivers` and `contracts::callback_failure_containment`, and the lib's
`sliver_persistent_header` tests. Caught: the controller built with no registry (both headers),
the rebind left out (both; the floating one by
`a_floating_header_follows_a_replaced_controller_and_frame_registry`), the trigger not
following in `did_change_dependencies` (same test) or, in the persistent host, in `create_state`, the snap mode or the
command not passed on update, the persistent host's controller not disposed, the remainder not
marking scrolling, its direction reversed or left out, a zero remainder marking scrolling (the
last case of `a_floating_header_returns_on_a_scroll_of_its_nested_body`), and a settle at rest
not ending the activity. Equivalent: `SliverFloatingHeaderState::dispose` leaving out its controller or its
trigger, since both dispose themselves on the drop that follows; the trigger
subscribing again to the same position, which keeps its slot and so its epochs; a rebuild
scheduled for a notification that stamps nothing, which carries the same epoch, refused by the
render object. `a_floating_header_follows_only_the_scroll_view_it_is_in` catches the old listener
kept, and the old position kept, when the header leaves every scrollable.

The fixes of the first review read, 16 mutants by hand, against `widgets_it` filtered to
`sliver_floating_header` and, for the floating header's layout, `render_object_harness`. Caught:
a snap policy's panic and a ballistic simulation's panic escaping the release's run start, the
activity cleared after the drag's end resumes its panic, the two activity writes in one
containment for a remainder, a key's activity writes uncontained, the direction written at
zero velocity, the activity cleared while a run goes on, the settle stopping an idle fling
controller, the remainder marking no activity, the default snap linear, 200 ms or 1 s, the snap
configuration not passed on a build, and the floating header recording its scroll offset after
the record's wake. Equivalent: the settle ending the activity at rest only and not after a
takeover, since a jump that takes the release over ends the activity itself and a takeover that
starts a run keeps it under either rule (`end_activity_at_rest` asks whether a run goes on).
The render view setting the configuration in `create_render_object` survived as well: every
build, the first included, pushes the configuration through `update_render_object`, so that
copy was removed.

The fixes of the second review read, 16 mutants by hand, against `widgets_it` filtered to
`sliver_floating_header` and `contracts::nested_scroll_channel`, and for the persistent snap start
`render_object_harness` filtered to `persistent_header`. Caught: the recorded direction reported
only for a release with velocity (the press that catches a spring), a rebuilt run's velocity
taken as the user's, a key's and a move's step leaving the activity raised, the controller's
first sample uncontained, `stop_fling` uncontained, which every stop of the fling controller
calls (the key that stops a fling), the raise of
a release's run uncontained, the boundary velocity uncontained, a move's step uncontained, each
of the three retirements of an unused simulation as a plain drop, the persistent snap start's two
edges, and the trigger keeping its listener or its position when the header leaves every
scrollable. A scroll view that gets another owner under a spring keeps the recorded direction:
an owner that starts with a direction of its own (tried by recording one in `ScrollOwner::new`)
fails `a_press_that_catches_a_spring_and_lifts_springs_in_the_users_direction`.

One deferred end and one post-frame capability, by hand against `widgets_it`: the run check
taken out of `ScrollActivity::end_after_frame` fails
`a_step_that_starts_no_run_ends_its_scroll_after_its_frame_unless_a_run_follows`, and so does the
key's end of the earlier form, which had no run check; the capability left unset in
`did_change_dependencies` fails `an_activity_listener_that_panics_leaves_the_step_taken`,
`a_nested_remainder_scrolls_the_outer_view_until_its_motion_ends` and
`a_scroll_view_whose_controller_is_replaced_mid_scroll_is_heard_to_end`, since every reader of it
reads `OwnerEnv`.

The fixes of the pull request's review comments, by hand against `widgets_it`: the trigger's
restart left out of `SnapTrigger::follow` fails
`a_header_moved_to_another_scroll_view_mid_drag_follows_only_its_scrolls`; the contact check
taken out of `ScrollOwner::rests` fails `a_key_pressed_during_a_drag_leaves_the_drag_scrolling`;
a `SideEffect` remainder taken as a step fails
`a_nested_settle_handed_to_the_outer_view_reports_the_users_direction`, whose outer view then
reports `Reverse` past the place the drag left it. The programmatic raise moved from
`ScrollController::service_command` to the owner: taking it out fails
`contracts::scroll_physics_and_activity`, `contracts::scrollbar`,
`a_floating_header_follows_only_the_scroll_view_it_is_in` and seven `scroll_listener` tests.

The fixes of CodeRabbit's read, by hand. The deferred end asking the owner that took the step
(the earlier `Weak` to it, `is_none_or`) fails the owner-replaced case of
`a_step_that_starts_no_run_ends_its_scroll_after_its_frame_unless_a_run_follows`, whose log then
shows the scroll ended under the successor's run. The stop left out of `SnapTriggerSlot::restart`
fails `a_header_moved_into_a_scrolling_view_stops_the_snap_of_its_old_view`, where the old snap
opens the header in the new view. In `family_child_sized_header`, the hide snap not retargeted
fails the grown-child case (the header stops with 30 of 80 shown), the settle decided in
`apply_snap_command` from the last layout fails the settle delivered before the layout of the
last steps, and a stop that keeps the owed settle fails the stop before that layout. The drag
folding its direction listeners' panics after the dispatch (a second `FirstPanic`) fails
`a_drag_step_resumes_the_first_of_a_listener_and_a_participant_panic`, which then resumes the
`post_scroll` panic. The tests made stricter: the configured snap read at 50 ms (37 shown) fails
with the widget passing the default ease (42 shown); the spring of
`a_press_that_catches_a_spring_and_lifts_springs_in_the_users_direction`, now toward 270, leaves
29.5 of the header shown when the trigger stamps no settle; the handoff test fails when the
outer view's remainder raises its activity and reports no direction. The Scroll-mode row read
mid-snap in `a_floating_header_shows_and_hides_on_scroll_direction` pins a layout no mutant of
the changed lines breaks.

Gaps: the RC10 entry "A sliver under a pinned header in a main-axis group publishes the part
the header covers" gained the floating header, which paints past its layout extent the same way
(read from the code; no test reads a floating header in a group yet). New entry "A floating
header hears a nested scroll only once the nested scrollable reaches its start". New entry "A
floating persistent header starts its snap from the layout before the scroll's last step".

### RC8

Built: `walk_virtualizer_band` (`crates/flui-objects/src/sliver/virtualized_band.rs`) takes a
`BandExtents`. `Measured`, which `RenderSliverList` passes, is the rule it had; `Authored` asks
the delegate for an index the offset index holds no answer for, refuses an answer that is not
finite or is negative, stores it with `set_measured` and lays the resident out tight on the main
axis at the stored extent. Both lists read an item's extent back with
`Virtualizer::extent_of` (`stored_extent`, which replaces `item_extent_from_virtualizer` and its
difference of two offsets). An item whose answer is zero takes no room, so the walk never
builds it and steps over a run of answered zero extents with one query; an authored band spans at
most `AUTHORED_BAND_LIMIT` (`UNBOUNDED_SENTINEL_WINDOW`) items that take room, counted by
`BandCut` from the first visible item in the first query and in each re-query, and one walk asks
at most that many answers it did not hold, so a run of zero extents of any length, at the top,
below visible rows or above the window, never takes the band from the visible rows past it. An
authored pass re-hints the unasked items with the band's mean only when it asked something, and
a pass that leaves every item answered sets the estimate to the mean of every answer
(`estimate_at_the_mean_of_every_answer`).
`crates/flui-objects/src/sliver/item_extent.rs` holds `ItemExtentDelegate` (`extent`,
`depends_on_dimensions`, `should_relayout`), `ItemExtentDimensions` (the viewport's main-axis
extent and the cross-axis extent, no scroll offset) and `EAGER_EXTENT_LIMIT`.
`RenderSliverVariedExtentList` (`sliver_varied_extent_list.rs`) keeps `SliverParts` with its
pinned children announced and `set_placement`, and marks its answers stale when a delegate of
another type, or one whose `should_relayout` answers true, replaces its delegate, or when the
dimensions change while the delegate reads them; `set_delegate` returns at once for the delegate
it holds. One `AnswerSettlement` (`answer_settlement.rs`) owns what a change of answers leaves
between layouts: the stale mark, whether a layout has shown the list, and the point a layout
took and did not return from. A layout takes the point its own scroll offset names on the rows
as last laid out (the first visible item's leading edge, the list's end past it, nothing at the
start), forgets stale answers, asks every item not yet answered within the eager limit, and
returns how far that moved the point, alone, as the correction of a pass that does nothing
else, or on its walked geometry for what the walk's own answers moved; either is returned once,
and the viewport keeps it whatever becomes of its pass. A layout a refusal or a panic stops
keeps its point for the next layout whose offset names the same row (RC9 gave the settlement
this shape, ADR-0417). Before a layout has shown the list nothing is owed, so
a list mounted at an offset lands there after a failed first layout too. A pinned row outside
the band whose answer the index does not hold is asked once and its answer kept by the
settlement beside the index; a band that reaches it stores that answer. `item_offset` gives a
row's offset from the index.
`crates/flui-view/src/element/sliver_varied_extent_list.rs` holds its `LazyMultiBoxRender`
block, whose configuration is the shared delegate, and the alias `SliverVariedExtentList` with
`new`; `crates/flui-widgets/src/scroll/sliver_varied_extent_list.rs` holds the view
`SliverVariedExtentList` (`builder`, `semantics_label`); `ListView::varied_extent(item_count,
extents, builder)` builds the alias through `configured`, the helper the measured builder now
shares; a focusable one anchors its sliver with the anchor its `FocusableList` creates when it
mounts (`RowOffsetsSliver`, so two mounts of one value never share it) and reaches an unbuilt row at the
offset `item_offset` gives, past the slivers before it, falling back to 50 px a row only while the
sliver is not laid out. The perf scenario `varied_extent_list_eager_layout`
(`perf_a_varied_extent_list_asks_every_extent_in_one_layout`, `crates/flui-widgets/tests/perf.rs`)
holds the frame after an invalidation of a 10,000-row list to 10,000 delegate calls and 18 rows
built. The gallery page `sliver-varied-extent-list`
(`examples/gallery/src/pages/widgets/scroll/sliver_varied_extent_list.rs`) shows
`SliverVariedExtentList`, and `EAGER_EXTENT_LIMIT`, `ItemExtentDelegate` and
`ItemExtentDimensions` are under `[widgets] support` in `examples/gallery/coverage.toml`. The
mapping decision "A lazy list records only measured extents" in
`crates/flui-objects/ARCHITECTURE.md` is rewritten as "A lazy list takes its extents from the
child or from a delegate" (the two sources, the dimensions without the scroll offset, the three
count cases, the eager limit and the band limit, the rule for each writer of the index), and the
pinned-children decision names the five slivers that share `PinnedChildren`.
`MAX_UNBOUNDED_WINDOW_CHILDREN` stays in `sliver_grid.rs` untouched.

No frozen crate changed. Recorded in `docs/gaps.md`: the refusal is a
`RenderError::contract_violation`, whose fields are static strings, so the error does not name
the index; the index and the answer go to a `tracing` error event
([gaps](../../../gaps.md#a-lazy-slivers-refusal-of-an-authored-extent-does-not-name-the-index-in-its-error));
the scenario holds work counts with `Baselines::hold`, not a measured window, so the limit is held
by its calls and not by what they cost
([gaps](../../../gaps.md#the-varied-extent-lists-eager-limit-is-held-by-its-calls-not-by-its-time));
`FocusableSliver` does not take a `SliverVariedExtentList`, so the sliver has no focusable form in
a `CustomScrollView`
([gaps](../../../gaps.md#a-varied-extent-sliver-has-no-focusable-form-in-a-custom-scroll-view)).

Decisions the spec left open: `BandExtents` is a private enum of the two sources rather than a
`MeasuredExtents` and an `AuthoredExtents` behind a trait, since the walk is its one caller and
the measured source holds no state; `RenderSliverVariedExtentList::new(delegate, item_count)`,
with the delegate as an `Rc<dyn ItemExtentDelegate>`, is the one constructor, since the lazy
element hands the shared delegate on; the authored band is bounded by the thousand items that
take room an unbounded window takes, counted from the first visible item, so rows so thin that a
thousand do not cover the cache window leave the rest of it unbuilt, and a zero-extent row is not
built, since it takes no room (the zero-extents row asserted a thousand built rows before and
asserts none now); a change of answers has one owner, `AnswerSettlement`, in place of a stale
flag, an anchor chosen from the count of answers and a correction returned once, whose rules
disagreed for a refusal, a panic, a first failed layout, an offset past the list's end and a
stopped viewport pass; every answer the walk asks is charged to the item visible at the asking
layout's scroll offset and the eager pass to no anchor, so the index's stored anchor is whatever
the last asking `set_measured` passed, and RC9's splice passes a placeholder anchor (design.md,
"The row a sliver keeps in place comes from the layout, not the index"); a pinned row outside the band
is asked once and laid out at its answer, kept beside the index since a pin moves no offset; an
authored pass re-hints only when it asked, so a list scrolled back to rows it asked keeps its
scroll extent, and a pass that leaves every item answered sets the mean of every answer as the
estimate of the items a larger count adds, whether or not it owed a correction; an answer of -0.0 is
accepted; a refused answer is the contract violation the pipeline poisons the list with, not an
error the frame returns, since the pipeline classifies it as structural, serves the last
committed geometry and keeps the frame; the never-asks row records each index the delegate is
asked for and asserts none at or past the count, where R5 names a delegate that panics there, and
the panic row holds what the pipeline does with a panicking delegate: the list is poisoned, the
answers before the panic are kept and the list recovers. Flutter's record is pinned as R5 lists it: #138912 by
the never-asks and zero-extents rows, #144390 by the counting-delegate and budget rows, PR #192384
by the exact-extent row, PR #131393 by the once-per-item contract the counting-delegate row holds.

Tests. Harness (`crates/flui-objects/tests/harness/varied_extent.rs`, the family
`family_varied_extent`): `harness_varied_extent_list_places_items_at_the_sum_of_their_extents`
(the four axis directions, an answer read from the viewport's main-axis extent, and the infinite
extent a shrink-wrapping viewport hands over),
`harness_varied_extent_list_gives_a_child_its_extent_whatever_the_child_wants`,
`harness_varied_extent_list_asks_the_delegate_once_per_item_between_invalidations` (a resize, a
delegate that keeps the answers, one that replaces them, one of another type, the delegate the
list holds handed on again),
`harness_varied_extent_list_asks_at_most_its_budget_in_one_layout`,
`harness_varied_extent_list_with_fixed_answers_asks_nothing_again_on_a_resize`,
`harness_varied_extent_list_never_asks_for_an_index_at_or_past_its_count` (and the count it holds
is no change), `harness_varied_extent_list_lays_an_item_out_at_exactly_its_extent` (and a pinned
item of this list and of `RenderSliverList` laid out and painted at its stored extent outside the
band, as in it, and a pinned row of a list above the eager limit asked once after an invalidation
and its answer stored when the band reaches it), `harness_varied_extent_list_refuses_a_non_finite_extent` (NaN, both
infinities and -1, mounted and replacing a delegate, then lifted),
`harness_varied_extent_list_of_zero_extents_builds_a_bounded_window` (no row built and a bounded
number of answers asked, in a viewport below and above the limit and in a shrink-wrapping one,
and the visible rows past runs of zero extents at the top, below visible rows, above the window
and above the eager limit, none of the run built),
`harness_varied_extent_list_with_an_endless_source_asks_only_its_window` (the band it retains,
and answers that raise the estimate above the window),
`harness_varied_extent_list_restores_a_deep_offset_without_walking_from_zero` (and a list whose
delegate was replaced before its first layout),
`harness_varied_extent_list_keeps_the_visible_items_in_place_when_items_above_are_first_asked`,
`harness_varied_extent_list_estimates_unasked_items_at_the_mean_of_its_answers` (and after an
invalidation that returned its correction alone, non-uniform answers replaced at offset 0, and
a list above the eager limit whose walk asks its last unanswered item),
`harness_varied_extent_list_placement_slides_moved_children_into_place`,
`harness_varied_extent_list_lands_a_jump_made_in_the_frame_of_an_invalidation` (a new delegate
and a shrink below the eager limit, each in the frame of a jump to the top),
`harness_varied_extent_list_recovers_from_a_delegate_that_panics`,
`harness_varied_extent_list_asks_only_the_items_a_count_change_adds` (20 grown to 30, 20,000
shrunk to 100 from the top and from 4000 px, its first visible row kept in place),
`harness_varied_extent_list_keeps_the_point_it_shows_across_an_interrupted_change` (a refused
answer and a panicking delegate part-way through a change, a change past the list's end with a
sliver after it, a correction owed across a viewport pass a failing sibling stopped, and a list
mounted at an offset whose first layout panics), `harness_sliver_list_records_each_child_at_its_own_extent`. In `shown.rs` the shared row
`harness_varied_extent_list_hits_and_publishes_a_child_only_where_it_paints` and
`harness_varied_extent_list_publishes_its_pinned_child_without_painting_it`; a row of
`configuration.rs` with its `shown`, `exact` and `pending_correction` layout facts; the list,
grid and fixed-extent rows unchanged. Widget tests (`crates/flui-widgets/tests/varied_extent_list.rs`,
over the scenario tester): `a_varied_extent_list_view_scrolls_to_an_exact_offset`,
`a_sliver_varied_extent_list_keeps_its_answers_across_a_rebuild` (its list node's name, and a
delegate of another type on a rebuild), `a_sliver_varied_extent_list_of_unknown_count_finds_its_end`
(every one of the 30 probed rows asked once), `a_focusable_varied_extent_list_view_reaches_its_last_row`
(rows of 60 px), `a_focusable_varied_extent_list_mounted_twice_reaches_a_row_by_its_own_index`
(one `ListView` value mounted in two viewports of different widths); the perf scenario above.

`cargo fmt --all`, `cargo clippy --locked -p flui-objects -p flui-view -p flui-widgets -p
flui-gallery --all-targets -- -D warnings` and `cargo clippy --locked -p flui
--no-default-features --test facade_it -- -D warnings`: clean. `cargo test --locked
--no-fail-fast -p flui-objects -p flui-view -p flui-widgets -p flui-gallery`, one crate at a time:
`flui-objects` 16 unit, 59 harness (1 ignored), 20 and 2 doc tests passed; `flui-view` 39 unit,
1 `error_view_recovery`, 8 perf, 109 `view_it` and 25 and 16 doc tests passed; `flui-widgets` 35
unit, 2 `image`, 1 nested-scroll, 27 perf, 1 routable, 284 `widgets_it` and 73 and 3 doc tests
passed; `flui-gallery` 16 `gallery_it` passed. `FLUI_PERF_BASELINE=check` passes the new
scenario. `tools/prose-check.sh` over the merge base prints nothing. Heli, nextest and cargo-gamma were
not installed, so plain cargo ran and the changed lines were mutated by hand.

Each changed line that carries behaviour was mutated by hand, one at a time, and the tests rerun.
Caught: `stored_extent` recovering the extent as a difference of two offsets; the ask's skip of
an answered index dropped; the eager pass dropped, never run, run from `>=` the limit (also by the
perf scenario's check) or asked against a zero anchor; the resident laid out loose; the in-band
item not asked; the band's ceiling dropped and the band limit
unbounded; the finiteness or the sign check dropped and a zero answer refused; the invalidation's
correction dropped or its sign reversed and its pass of its own dropped; new dimensions always or
never forgetting the answers, and not recorded; a delegate that replaces ignored and every
delegate replacing; the `exact` layout fact inverted; a first estimate of 5; the band's children
not shown. Survivors of the first run, pinned by the rows named above and caught on the rerun:
the re-hint always, never, without its check of an asking pass, and without its check of an
unasked item (the rule is now the asking pass alone); the re-query's two span clamps and its
floor (replaced by `BandCut`); a delegate of
another type ignored; the count it holds answered as a change; the pinned item laid out loose;
placement dropped, and a pass with a pending request taken as settled; the retained band not
emitted. In the widgets: `ListView::varied_extent` building the measured list; the wrapper's
`semantics_label` not forwarded; the adaptor's `update` not handing the delegate on; the count
the adaptor is created with halved (caught by the unknown-count test; an exact count is pushed
again by `update_render_object`). Removed on
reading: `set_item_count`'s own `set_count` on the index, a second writer of the count, since the
walk's `set_count` repeats the count before anything reads the index.

The review's fixes were seen to fail with the fix reverted: the new rows and cases ran against
the head each review read, in a worktree of its own. At the first review's head
`…_lands_a_jump_made_in_the_frame_of_an_invalidation` (both cases, at 160,000 and 1,480 px), the
zero-extents cases and the same-`Rc` case of `…_asks_the_delegate_once_per_item_between_invalidations`
fail, and the focus test fails with the row offset put back to 50 px a row. At the second
review's head (35ee89eb), with each assertion made to report and go on so that every case is
seen: every case of `…_keeps_the_point_it_shows_across_an_interrupted_change` but the scroll to
3,000 (a refusal and a panic part-way land at 2,000 for 4,000, the shrunk count at 2,000 for
2,800, past the end at 8,960 for 9,000 with the sliver after it moved 40 px, the stopped pass at
2,000 for 6,000, the list mounted at 2,500 at 4,000); every zero-extents case (a thousand rows
built, the visible rows past each run missing); the non-uniform answers at offset 0 and the
windowed list's last answer in `…_estimates_unasked_items_at_the_mean_of_its_answers`; the
pinned row after an invalidation above the eager limit (50 px for 150 and 170) and asked again
when the band reaches it; the infinite band mean (the offset moved to 0); and
`a_focusable_varied_extent_list_mounted_twice_reaches_a_row_by_its_own_index`. The shrink-wrap
case of `…_places_items_at_the_sum_of_their_extents` pins a documented fact and passes there.

Mutated by hand and caught on the fixed code: `viewport_main_axis_extent` read from the cross
axis; the pinned closure of either list taking the difference of two offsets; the resident laid
out at a vertical-only tight size; the `Rc::ptr_eq` short-circuit dropped; a replaced delegate or
new dimensions not marking the answers stale; `item_offset` halved; the held pinned answers not
forgotten with the index's or asked again for a row the index holds (the mutations of
`AnswerSettlement`'s point are RC9's, which reshaped it); in the walk, a
zero row counted as taking room, built, or its resident skipped, the band's asks unbounded, the
band's mean not checked for a finite value, the cut counted from the cache's first item, and the
mean of every answer set while items are unanswered. Survivors, each shown to change nothing a
test can see: the held pinned answers kept for rows no
longer pinned (they bound the cache; each held answer is the current delegate's, so the walk
stores the same value it would ask); the jumps over a run of answered zero extents in
`next_taking_room` and `previous_taking_room` replaced by steps of one (the same items, at a cost
in the run's length); `offset <= 0.0` and `start <= 0.0` made strict (item 0 lies at offset 0, so
both branches give the same answer). `preceding_scroll_extent` in the focus's row offset is 0 for
the one sliver a `ListView` viewport holds, so dropping it changes nothing a `ListView` can show.

`perf_the_application_starts_to_its_home_screen` (`tests/perf.rs`, baseline
`perf/baseline/app_start.toml`): the acceptance application's focusable `ListView::builder`
costs nothing for the varied-extent form. The focus state keeps one `AnchoredLayout` (the
anchor and the pipeline it reads through) in place of the closure that read a sliver's axis,
and `ListView` holds the delegate alone, so the start allocates 8 bytes fewer than on `main`
at 8eaf500a (1,485,957 against 1,485,965 bytes, 5,439 allocations each, measured with the
bless command's features at `opt-level` 0). The baseline is not raised.

The CodeRabbit round at 9380f172 had six findings, each fixed in 2d20fa37. An authored band's
cut that starts above the range it covered no longer ranges over the inverted span (the 0.1 px
rows mounted at 5,000 in `…_of_zero_extents_builds_a_bounded_window`). The correction a walk's
own answers make went to `AnswerSettlement`, whether the walk returned it, failed part-way or
was followed by a failure, and the list keeps no copy between layouts (the failed walk, the
pinned row refusing after the walk, the stopped pass after a walk and the correction lost to
rounding at 1e16, in `…_keeps_the_point_it_shows_across_an_interrupted_change`); RC9 reshaped
that owner, and its evidence below holds the mutations of the settlement as it stands. The
four test findings: the eager
pass's index trace is compared sorted with its repeats, the request log is drained once, the
tiny rows at 300 hold `BOUND`, and the deep jump of the endless source must ask rows. Mutated by
hand and caught: the inverted-span skip.

### RC9

Built: `crates/flui-objects/src/sliver/sliver_tree/` holds `RenderTreeSliver` (`mod.rs`), the
roster's types (`roster.rs`: `TreeRowDelegate`, `RosterRevision` of a `RosterId` from a private
`AtomicIdMint` and an edit number, `RosterEdit`), `TreeIndentation` (`indentation.rs`:
`try_new`, `STANDARD`, `NONE`), `TreeReveal`, `MAX_TREE_REVEALS` and the private `RevealMap`
(`reveal.rs`), whose `RevealedRows` states the rows as the reveals place them to the
`AnswerSettlement` the tree shares with the varied-extent list (`answer_settlement.rs`,
`LaidRows`). The walk takes the rows' placement
through `BandRows` (`virtualized_band.rs`: `window` maps the viewport's window through the reveal
map, `inset` narrows each row's cross-axis extent), `AuthoredExtents::placed_by` and
`band_geometry`; the tree's walk requests a row that has no child and never hears that it has
none, so nothing truncates its count. `ExtentAnswers` with its `ItemAnswers` adapter
(`item_extent.rs`) lets the varied-extent list and the tree share `AuthoredExtents`, and
`PinnedAnswers` (`pinned.rs`) their answers for pinned rows outside the band. A layout splices
each edit since the applied revision into the offset index (an edit naming more removed rows
than run from its start removes all of them, in the index and the settlement alike), resets on
another roster, an outrun log, an edit past the rows or edits that do not add up, and then
asks the revision where the row at the top went (`TreeRowDelegate::row_of`); it asks in its
eager pass every row the index holds no answer for, ignores the element's item count, lays a
pinned row outside the band out at its own answer, keeps one `AnimationSample` per reveal
(reused by its animation's identity, marked for layout on a tick), drops a row the reveal clip
hides whole from the shown record, and sets a row in from the right when the cross axis runs
backward. `crates/flui-view/src/element/sliver_tree.rs`
holds its `LazyMultiBoxRender` block, `SliverTreeConfig` and the alias `SliverTree`.
`crates/flui-widgets/src/scroll/tree_sliver/` holds `TreeSliver` (`indentation`, `duration`,
`controller`), `TreeNodeSource`, `TreeRow`, `TreeRowExtent` (`fixed`, `by`, `same_as`),
`TreeSliverController` (`toggle`, `expand`, `collapse`, `is_expanded`; `TreeCommandError::Detached`
and `Busy`), `TreeSliverState` and `DEFAULT_TREE_TOGGLE_DURATION` (150 ms); the roster
(`roster.rs`) shares its rows copy on write with each revision, logs its latest 64 edits and
hands the rows an edit removes back to the model. The model runs each command, build and
lifecycle hook through `flui_foundation::panic::commit`, retiring every node, row, reveal and
roster it lets go of and releasing them once the borrow ends; a controller drives one tree at
a time, and a second tree given it waits and takes it over when the first lets go; the walk
of the source shows each node's children once, on a mount and on a toggle, and stops at 2^20
rows, logging both refusals; a block's animation stays until its rows are gone; a row of an
animating block is wrapped in an excluding `ExcludeFocus`. Each
row is keyed by its node and wrapped in a tree item's `Semantics`. The gallery page `tree-sliver`
(`examples/gallery/src/pages/widgets/scroll/tree_sliver.rs`) shows `TreeSliver`, and the other
new names are under `[widgets] support` in `examples/gallery/coverage.toml`. "Mapping decisions"
in `crates/flui-objects/ARCHITECTURE.md` gains "A tree sliver lays out a roster's rows and keeps
the shown row in place" and the pinned-children decision names the six slivers;
`crates/flui-widgets/ARCHITECTURE.md` gains "A tree sliver owns its expansion, its rows and its
reveals in one model".

No frozen crate changed. The viewports of `flui-objects` apply a correction in a degraded pass
and keep a pass's corrections on every exit (`ViewportCore::keep_corrections`), which ADR-0054
decision 2 now states. Recorded in `docs/gaps.md`: the five records of `flui-rendering` that
still teach the splice sum ADR-0417 superseded
([gaps](../../../gaps.md#flui-rendering-documents-a-splices-correction-as-the-scroll-correction-of-an-edit));
the entries on a lazy sliver's corrections restated for the settlement's rule, and the one
about a correction carried over a stopped pass removed, since the viewport applies it in that
pass; the refusal of an authored extent names no index in its error, for
the tree as for the varied-extent list
([gaps](../../../gaps.md#a-lazy-slivers-refusal-of-an-authored-extent-does-not-name-the-index-in-its-error)); a tree sliver
builds the rows a reveal hides, and a block of more than a thousand rows cuts the band while it
animates ([gaps](../../../gaps.md#a-tree-sliver-builds-the-rows-a-reveal-hides)); the list
publishes an unknown size, not a tree, no row publishes its set size, and the development
agent's outline carries a level only on a heading
([gaps](../../../gaps.md#a-tree-sliver-publishes-a-list-of-unknown-size-not-a-tree)); the tree
has no keyboard traversal ([gaps](../../../gaps.md#a-tree-sliver-has-no-keyboard-traversal)).

Decisions the spec left open: the correction an edit, a reveal's progress or a walk's answers
owe is one owner's, the `AnswerSettlement` the list already had. A layout takes the row its own
scroll offset names on the rows as last laid out, moves it with each edit (a removed row lands
on the edit), and returns how far the rows as laid out now moved it, once: alone before the
walk, or on the walk's geometry. The viewport keeps a correction whatever becomes of its pass,
a layout that fails keeps its row for the next one whose offset names it, and a roster the
index cannot be edited into says where the row went. The splice's own correction and the
walk's index-space correction are
discarded, since both are in the index's coordinates and wrong by what the blocks above hide
while a reveal runs: ADR-0417 states the rule and supersedes ADR-0051 decision 1's
structural-edit clause, and its accumulator for a sliver whose rows its offset index does not
place, and design-parity.md (W9, writer 1) and `docs/gaps.md` link it. The first step's question is settled: the lazy element re-slots a keyed row whose
index moved, so a row keeps its state when rows are inserted above it
(`a_row_keeps_its_state_when_rows_are_inserted_above_it`). A reveal's tick marks layout only;
`set_reveals` marks layout and semantics. Past `MAX_TREE_REVEALS` (32) the render object shows
the extra blocks whole and the widget finishes its oldest reveal. A toggle changes the rows at
once without a duration or without a `Vsync` above the tree, and under reduced motion, where
the motion clock settles the block's controller at its first sample. The roster's rows are copied once
per batch of edits between two builds, `O(n)`, and the node index a revision uses to find a key
is built on the first lookup; a node listed twice answers its first row and is logged. A
roster that spends every edit number goes on under a new identity, which the render object
meets as a replaced roster. The widget reports each row's position among its siblings and no set size, and the
list's mapping makes no row a member of its set.

Tests. Harness (`crates/flui-objects/tests/harness/tree_sliver.rs`, the family
`family_tree_sliver`): `harness_tree_sliver_indents_a_row_by_its_depth` (and a new indentation,
the refused ones, a pinned row outside the band),
`harness_tree_sliver_indents_from_the_right_in_rtl`,
`harness_tree_sliver_paints_a_row_at_its_offset_minus_the_scroll_offset`,
`harness_tree_sliver_reveal_clip_starts_at_the_parent_rows_trailing_edge` (the parent at row 0
and row 1, and a horizontal tree), `harness_tree_sliver_reveal_clip_holds_under_a_scroll_offset`,
`harness_tree_sliver_a_row_under_the_reveal_clip_takes_no_hit`,
`harness_tree_sliver_a_nested_reveal_is_clipped_by_both_blocks` (and a crossing reveal left
out), `harness_tree_sliver_a_toggle_asks_only_for_the_rows_it_adds`,
`harness_tree_sliver_two_toggles_in_one_update_apply_in_order` (and an edit that names more
removed rows than remain, at two scroll offsets),
`harness_tree_sliver_an_outrun_edit_log_resets_the_index` (and edits that do not add up),
`harness_tree_sliver_a_toggle_above_the_viewport_keeps_the_top_row_in_place` (an unrevealed and
a half-revealed block, a removal that takes the top row, a jump in the frame of an edit, an
insert at the start, a pass the viewport lays out over a failed sliver, a viewport scrolled
past the tree's end with a sliver after it),
`harness_tree_sliver_the_revision_and_reveals_it_holds_are_no_change`,
`harness_tree_sliver_a_replaced_roster_with_the_same_edit_number_resets_the_index`,
`harness_tree_sliver_ignores_an_item_count_that_differs_from_its_revision` (a count above and
below the rows, every row still built),
`harness_tree_sliver_keeps_the_top_row_in_place_when_rows_above_are_first_asked` (with and
without a reveal above), `harness_tree_sliver_builds_the_rows_a_hidden_block_brings_into_view`,
`harness_tree_sliver_asks_every_row_again_when_the_dimensions_its_rows_read_change` (and fixed
extents asking nothing again), `harness_tree_sliver_refuses_a_non_finite_extent`,
`harness_tree_sliver_lays_a_pinned_row_out_at_its_own_extent`,
`harness_tree_sliver_a_walk_that_fails_owes_what_its_answers_moved` (a refusal in the walk, a
panic in the walk, a refusal after it),
`harness_tree_sliver_a_correction_outlives_the_pass_that_asked_for_it`,
`harness_tree_sliver_a_change_in_a_frame_that_moves_the_offset_keeps_the_top_row`,
`harness_tree_sliver_a_replaced_roster_keeps_the_top_row_it_still_holds`,
`harness_tree_sliver_a_replaced_roster_owes_nothing_of_the_rows_it_replaced`,
`harness_tree_sliver_a_failed_layout_keeps_its_row_while_the_offset_names_it`,
`harness_tree_sliver_a_removal_of_the_tail_with_the_top_row_lands_on_the_new_end`,
`harness_tree_sliver_forgets_a_pinned_rows_answer_with_the_rows_or_dimensions_it_was_for`,
`harness_tree_sliver_animates_at_most_its_limit_of_blocks`. In
`shown.rs` the shared row `harness_tree_sliver_hits_and_publishes_a_child_only_where_it_paints`,
`harness_tree_sliver_publishes_its_pinned_child_without_painting_it` and the tree sliver among
the keeper guard's lazy slivers; `harness_lazy_slivers_keep_a_pinned_child_out_of_band` takes it;
a row of `configuration.rs` with its `shown`, `exact` and `pending_correction` layout facts. The
splice's own tests in `flui-rendering` are unchanged. Widget tests
(`crates/flui-widgets/tests/tree_sliver.rs`, over the scenario tester):
`a_tree_asks_for_a_nodes_children_only_when_it_expands`,
`a_toggle_without_a_duration_changes_rows_at_once` (and a child row set in by one level),
`collapsing_a_node_removes_its_rows`, `a_second_toggle_during_a_reveal_turns_it_back`,
`a_parent_collapsing_over_an_animating_child_drops_its_animation`,
`collapsing_every_node_after_expanding_every_node_settles`,
`a_multilevel_collapse_slides_by_its_whole_descendant_extent`,
`collapsing_the_last_parent_at_the_end_of_the_scroll_keeps_rows_on_screen`,
`a_row_keeps_its_state_when_rows_are_inserted_above_it`,
`a_changed_extent_rule_starts_a_new_roster` (an equal fixed rule keeping a reveal halfway,
another rule laying the rows out at its extent, a function rule kept across rebuilds, a toggle
asking it only for the rows it adds, another function),
`a_toggle_during_a_layout_builder_pass_keeps_rows_and_extents_in_step`,
`a_tree_row_publishes_its_level_and_expanded_state`,
`collapses_that_settle_together_each_remove_their_rows`,
`a_node_whose_drop_panics_in_a_collapse_leaves_rows_and_expansion_in_step` (the node's own Drop
and a removed row's, and both),
`an_expansion_drops_none_of_the_nodes_it_walks`,
`a_node_whose_hash_panics_in_a_collapse_leaves_the_node_its_rows_and_its_clock_as_they_were`
(each hash of a collapse, with the block revealing, shown and removed at once),
`a_node_whose_clone_panics_in_an_expansion_leaves_the_node_collapsed`,
`a_source_that_panics_in_a_walk_drops_no_node_while_the_tree_changes_its_rows`,
`a_toggle_that_fails_to_make_room_for_its_animation_changes_nothing`,
`a_block_whose_removal_keeps_panicking_stops_asking_for_builds`,
`a_node_under_a_collapsed_ancestor_starts_as_its_source_says_when_it_gets_a_row`,
`a_mount_asks_the_children_of_a_node_that_starts_expanded_once`,
`a_build_that_changes_no_row_copies_no_node_for_its_keys`,
`a_node_whose_clone_panics_while_a_block_is_removed_leaves_the_block_to_the_next_build`,
`a_controller_drives_the_first_tree_that_holds_it`,
`a_tree_that_replaces_another_in_one_build_takes_its_controller_over`,
`a_source_that_lists_a_node_again_shows_its_children_once`,
`an_expansion_stops_at_the_limit_of_rows_and_drops_no_node_while_it_changes_its_rows`,
`a_restart_and_a_dispose_drop_no_node_while_the_tree_changes_its_rows`,
`reduced_motion_changes_rows_at_once`, `a_row_of_a_block_that_is_revealing_takes_no_focus`,
`a_toggle_above_the_viewport_keeps_the_top_row_at_the_top_through_its_animation`,
`a_new_roster_keeps_the_row_at_the_top_by_its_node`,
`a_source_whose_children_never_end_shows_at_most_its_limit_of_rows`,
`a_row_that_fails_to_build_keeps_the_rows_after_it`,
`a_controller_answers_detached_and_busy`, `a_replaced_controller_or_source_starts_a_new_roster`,
`a_thirty_third_reveal_finishes_the_oldest`. Flutter's record is pinned as R6 lists it.

`cargo fmt --all`, `cargo clippy --locked -p flui-objects -p flui-view -p flui-widgets -p
flui-gallery --all-targets -- -D warnings` and `cargo clippy --locked -p flui
--no-default-features --test facade_it -- -D warnings`: clean. `cargo test --locked
--no-fail-fast` over the four crates: `flui-objects` 16 unit, 64 harness (1 ignored), 20 and 2
doc tests passed; `flui-view` 40 unit, 1 `error_view_recovery`, 8 perf, 114 `view_it` and 25
and 16 doc tests passed; `flui-widgets` 35 unit, 3 `image`, 3 `image_async`, 4
`image_network`, 1 nested-scroll, 30 perf, 1 routable, 339 `widgets_it` and 75 and 3 doc tests passed; `flui-gallery` 22 `gallery_it`
passed. `tools/prose-check.sh` over the merge base prints nothing. Heli, nextest and
cargo-gamma were not installed, so plain cargo ran and the changed lines were mutated by hand.

Each changed line that carries behaviour was mutated by hand: 64 mutants in `flui-objects` (42),
`flui-view` (4) and `flui-widgets` (18), each behind a switch read from the environment in a
scratch build of the head, run one at a time against the harness and the widget tests; the
switches were then removed and the files restored from the commit. Caught on the first run
(37): the recorded row left unmoved by an edit and the correction never returned alone; the shift
counting a block from the row after its start, a block hiding its shown fraction, nested blocks
adding nothing to the enclosing one, the clip's start not moved by the blocks above, the clip
replaced by the innermost block's, a hidden row taken as shown, a block's extent counting what
its nested blocks hide, a block uncovering its whole extent; edits never spliced, the recorded row not
moved by an edit, the item count obeyed, the inset ignored when the cross axis runs backward, a
hidden row shown, no clip on a shown row, the eager pass skipped or never run, the geometry at the
index's total, the inset not clamped, the walk laying a row out at the full cross extent; the
adaptor's `update` not handing the rows or the reveals on, its item count zero; in the widget,
children asked for collapsed nodes, a second toggle starting a new block, settled blocks never
finished, toggles never animating, an extent rule change ignored, keys finding no row, the level
at the depth, the expanded state not published, a collapse removing its rows at once, a settled
collapse keeping them, every position zero, reveals not handed over, every extent 50. Survivors
of the first run, pinned by the cases named above and caught on the rerun (21): a removed top
row not landing on the edit; an owed correction not walked again at its offset; the walk's own
moves dropped or taken in the index's coordinates; the point recorded at the sliver's start; a
recorded point applied at another offset; the window not mapped through the reveal map, in the
map and in the walk; a crossing reveal kept; a revision whose edits do not add up applied; new
dimensions not marking the answers stale; the tree's anchor not forgotten on a reset; the revision held
and the reveals held taken as a change; a pinned row placed at the leading edge; a new
indentation ignored; a refused indentation accepted; in the widget, the roster's edit log not
kept or never reaching the applied revision, any two function rules taken as the same, every
row at depth 0. Three of these (an owed correction not walked again, a recorded point applied at
another offset, the anchor not forgotten on a reset) mutated the tree's own anchor, which the
shared settlement has replaced; the last paragraph of this section holds the settlement's.
Survivors of that round, each shown to change nothing a test can see: the eager
pass's inserted ranges and the walk's truncation at `ChildLayout::NoChild` for the tree, both
since removed (the offset index is the one record of which rows are answered, and the tree's
walk never hears `NoChild`); a row's `layout_offset` left at its index offset (no production
code reads a sliver child's `layout_offset`); `Model::remove_block` keeping the reveals inside
the block (the build's sweep of reveals whose
node left the roster drops them, at the latest when the inner clock settles, and no row they
covered is shown meanwhile); `create` ignoring the configuration's reveals (`TreeSliver`'s first
build has none, and its sliver element is not created again while its reveals run; the next
`update` hands them on).

The fixes of the first independent read were each taken out once in the working tree, and a test
failed every time: a pinned row laid
out at the index's extent (`harness_tree_sliver_lays_a_pinned_row_out_at_its_own_extent`); the edit arithmetic
`row < at + removed` (an overflow in `harness_tree_sliver_two_toggles_in_one_update_apply_in_order`);
new dimensions marking fixed answers stale
(`harness_tree_sliver_asks_every_row_again_when_the_dimensions_its_rows_read_change`); the clip's
width and height swapped on a horizontal tree
(`harness_tree_sliver_reveal_clip_starts_at_the_parent_rows_trailing_edge`) and the shift past
the end negated (the toggle-above row); the refusal
bypassed for the tree (`harness_tree_sliver_refuses_a_non_finite_extent`); one more reveal than
the limit taken (`harness_tree_sliver_animates_at_most_its_limit_of_blocks`); in the widget, the
index loop of `settle` (`collapses_that_settle_together_each_remove_their_rows`), a collapse
unmarking and dropping the node before it removes the rows, and the roster dropping its removed
rows before it mints the edit number
(`a_node_whose_drop_panics_in_a_collapse_leaves_rows_and_expansion_in_step`), a second tree
taking over a held controller (`a_controller_drives_the_first_tree_that_holds_it`), the walk
expanding a node met again (`a_source_that_lists_a_node_again_shows_its_children_once`), the row
limit lifted (`a_source_whose_children_never_end_shows_at_most_its_limit_of_rows`), `Busy` and
`Detached` swapped (`a_controller_answers_detached_and_busy`), a changed controller or source
keeping the roster (`a_replaced_controller_or_source_starts_a_new_roster`) and one more reveal
than the limit kept (`a_thirty_third_reveal_finishes_the_oldest`).

The fixes of the second independent read, of the change and of ADR-0417, were checked in two
ways. With the sources of `flui-objects` at the head that read saw and
the harness of this one, six of the tree rows named above and the list's interrupted-change
row fail. With the widget's sources at that head, eight of the widget tests added for it
fail.
Broken by hand on the fixed code and caught: a viewport that applies no correction in a
degraded pass (both rules of the list's stopped-pass case, 250 px and 250,500 px away);
`forget_pinned` dropped from `splice` and from `replace`, and the stale branch keeping the
pinned answers (`harness_tree_sliver_forgets_a_pinned_rows_answer_with_the_rows_or_dimensions_it_was_for`);
`follow(None)` keeping the point
(`harness_tree_sliver_a_replaced_roster_owes_nothing_of_the_rows_it_replaced`); the tail arm of
`Shown::shift` (`harness_tree_sliver_a_removal_of_the_tail_with_the_top_row_lands_on_the_new_end`);
a failed layout's point kept at any offset, and a row that spans nothing
(`harness_tree_sliver_a_failed_layout_keeps_its_row_while_the_offset_names_it` and the list's
scrolled-to-another-row case); in the widget, the row limit of a toggle, the walk's record of
the nodes it expanded and the hand-over of a controller. `reduced_motion_changes_rows_at_once`
passes without any policy read in the widget, since the motion clock settles the block's
controller; it fails when that controller is built with `AnimationBehavior::Preserve`. Not
held by a test: the cost of the measurement (ADR-0417, "Confirmation"); and a node dropped
inside the model's borrow while a tree is disposed, since a node's `Drop` in
`a_restart_and_a_dispose_drop_no_node_while_the_tree_changes_its_rows` asks the controller,
which a disposed tree has let go by then, so it answers `Detached` wherever the node is
dropped.

### RC37

Built: `GeometryObserver`, `ObservedGeometry` and `GeometryObserverState` in the new module
`crates/flui-widgets/src/observe/` (`geometry.rs`, and `leader.rs` with the private
`ObservedLeader`, a `RenderLeaderLayer` under the observer's own `LayerLink`), exported from
`flui_widgets` and the observer from its prelude. The state mints the link and, in
`create_state`, takes `PipelineCell::watch_leader` on it with the element's post-frame lane. It
owns the watch and the listener's `Subscription` in one `Option`, dropped with the state; the
listener holds a `Weak` to the record that keeps the latest callback, and delivers through
`commit` and `WriterSource::write`, so the callback receives an `EventContext` and writes
signals. The pipeline owner's comparison of each watch with each applied scene decides when a
delivery is queued; the record also keeps the geometry its last report carried, and a delivery
that finds that geometry again runs nothing, since a delivery a panic put off reads the watch a
frame later. The crate's `ARCHITECTURE.md` states both ("An observer is a watch on a leader it
places", "An observer keeps the geometry it last reported"), and the gallery page
`examples/gallery/src/pages/widgets/layout/geometry_observer.rs` shows a scrolled row and a
scaled box reporting.

Decisions the spec left open, taken here:

- The corner is reported in logical pixels. The watch reads it in the scene root's device
  pixels, so the observer divides by the pipeline's device pixel ratio when it reports. A
  scale-factor change queues a delivery for a stationary child, which the observer filters by
  comparing the logical geometry with the last report and runs no callback for; a logical move
  that a scale change cancels in device pixels is not seen. `docs/gaps.md` records both ("A
  leader watch reports a corner in device pixels beside a size in logical pixels"), and the
  scale-factor path is untested because a scenario `Tester` cannot change a window's scale
  factor.
- The first frame that paints the child reports, unlike Flutter's `SizeChangedLayoutNotifier`,
  which skips the first size. A child taken offstage is not reported while it is out, and
  painted again it reports even at the place it left, except across a deferred delivery that coalesced the round trip (`docs/gaps.md`). A hidden window draws no frame and keeps
  its scene, so the last report stands and the window's return reports only what changed
  meanwhile.
- A callback that panics stops that frame's post-frame lane: the reports queued after it run in
  the next frame, which the lane asks for, with that frame's geometry, and the change it
  panicked on is not delivered again. Carrying the geometry with the queued delivery was
  rejected: the frame that moves the child back queues nothing while a delivery waits, so the
  callback would end on a geometry the child left, and it would change the watch in
  `flui-rendering`.
- No `dispose` hook: the watch and the subscription drop with the state. A `dispose` that
  cleared the field was a hand mutation no test could catch (below), since the state's drop
  follows it in the same unmount.
- An element with no pipeline or no post-frame lane logs a `tracing` warning and reports
  nothing. No `Tester` window reaches that branch.
- The perf scenario holds each window with `Baselines::hold_measured`, not `hold_scaling`: the
  leader of each observer is a layer the spinner's composited-layer update copies, so the heap
  grows faster than the observers (the counts are in the two baseline files). `docs/gaps.md` records the cause
  ("A composited-layer update copies every observer's leader in its boundary"), which closes
  on `hold_scaling` at an empty heap. The scene work equals that of plain rows.
- Pitfalls checked (design-beyond W19): Compose's `onGloballyPositioned` runs when the position
  "may have changed", and its newer `onLayoutRectChanged` (`registerOnLayoutRectChanged` on a
  node) takes a throttle and a debounce; the observer reports a change alone.
  flutter/flutter#95974 and #96959 (a leader that moves to another render object within a
  frame), seen as search results only, are pinned by the global-key move of
  `a_geometry_observer_reports_where_its_moved_or_shown_subtree_lands`.

Tests: the module `crates/flui-widgets/tests/geometry_observer.rs` of `widgets_it`:
`a_geometry_observer_reports_a_size_change_once`,
`a_geometry_observer_reports_a_scroll_that_moves_it` (a `CustomScrollView` under a
`Transform::translate` on a window of two device pixels each, the corner in logical pixels),
`a_geometry_observer_reports_nothing_when_nothing_changed`,
`an_observer_whose_subtree_does_not_move_runs_nothing_in_a_frame` (an `AnimatedOpacity` beside
it at full motion, five frames or more that each apply a scene),
`a_rebuilt_observer_calls_its_new_callback`,
`an_observer_that_changes_nothing_requests_no_frame` (one frame after a resize for a quiet
callback, two for one that writes a signal),
`an_observer_callback_that_resizes_its_subtree_settles` (reports 60, 20, 40, 60 over three
frames, then none), `a_panicking_observer_leaves_the_others_reporting` (the second observer's
report absent from the panicking frame and present after one more pump),
`an_observer_that_panicked_reports_its_next_change`,
`a_deferred_report_of_a_child_moved_back_runs_nothing` (the put-off report finds the child back
where it was last reported), `a_disposed_observer_runs_no_callback` (removed in the frame that
would have moved it, its captures released),
`a_geometry_observer_reports_where_its_moved_or_shown_subtree_lands` (a global-key move that
creates the holder's state once, and an offstage round trip),
`an_observer_under_a_transform_reports_its_laid_out_size` (a scale by 1.5 reports the laid-out
size and the moved corner; a perspective that puts the corner behind the eye reports no corner)
`an_observer_under_a_transform_that_scales_to_nothing_reports_nothing` (a `Transform::scale(0.0, 0.0)`
paints no leader, so nothing is reported) and `a_hidden_window_shown_again_reports_only_what_changed`.
`perf_observers_under_a_spinner_report_nothing_while_nothing_moves`
(`crates/flui-widgets/tests/perf.rs`, baselines `spinner_over_100_observed_rows.toml` and
`spinner_over_300_observed_rows.toml`): 30 spinner frames over 100 and 300 observed rows, each
observer reports once before the measured window and none inside it, the scene counters equal
those over plain rows, and plain rows ask the heap for nothing. The tests RC44 names are left to
RC44.

Owed after the merge: the `instructions` line of the two new baselines, which main's
`perf-gates` checks for a `hold_measured` window and blesses on its runner alone
(`docs/testing.md`). The full lane on the branch at `0c058f23` (run 47992880528) passed every
job but `perf-gates`. That job reached the two scenarios, which failed only on the missing line,
and then stopped at its 30-minute limit on `dashboard_linear`'s 3 000-message resize under
callgrind, before its bless step wrote the artifact. Main's `perf-gates` has not passed for the
same reasons, so main's next bless writes both lines.

Checks: `cargo fmt --all`; `cargo clippy --locked --all-targets -p flui-widgets -p
flui-gallery -- -D warnings`: clean. `cargo test --locked --no-fail-fast -p flui-widgets -p
flui-gallery`: 35 unit, 3 `image`, 3 `image_async`, 4 `image_network`, 1 `nested_scroll_ui`, 31
perf, 1 routable, 323 `widgets_it`, 75 and 3 doc tests, and 22 `gallery_it` passed,
`every_catalog_export_is_shown_or_classified` and `every_page_opens_at_its_route_and_settles`
among them. `tools/prose-check.sh` against the merge base prints nothing. Heli, nextest and
cargo-gamma are not installed in this session, so the mutations were made by hand.

Mutations, made by hand: the corner left in device pixels, and its `y` alone left so, caught
by the scroll test; the callback never called and the report never made, caught by every test
of the module; the rebuilt view's child kept and its callback kept, caught by
`a_rebuilt_observer_calls_its_new_callback`; the leader created under a fresh link and
`update_render_object` never setting the link, applied together, caught by every test of the
module; the kept geometry never compared, caught by
`a_deferred_report_of_a_child_moved_back_runs_nothing`; the kept geometry not cleared when a
report finds the leader out of the scene, caught by the offstage round trip of
`a_geometry_observer_reports_where_its_moved_or_shown_subtree_lands`; a `None` corner reported
as the window's origin, caught by `an_observer_under_a_transform_reports_its_laid_out_size`.
Equivalent: the link lines each alone, since the element runs `update_render_object` after
`create_render_object` on the first build, so either line alone places the leader under the
observer's link. A `dispose` that cleared the watch survived and was removed. The no-pipeline
branch is not reachable from `Tester`. A singular scale does not reach a `None` corner: the
child under it is not painted, so it is not reported, as the field's documentation says.

Files outside the task's list: `crates/flui-widgets/src/lib.rs` (the module, exports and
prelude), `crates/flui-widgets/tests/main.rs` (the module), `crates/flui-widgets/tests/perf.rs`
and `tests/perf/baseline.rs` with the two baselines, `crates/flui-widgets/ARCHITECTURE.md`, the
gallery page, its place in `examples/gallery/src/pages/widgets/layout/mod.rs` and
`examples/gallery/coverage.toml` (`GeometryObserverState` and `ObservedGeometry` under
`support`), `changelog.d/render-coverage-rc37.md`, `docs/gaps.md` (two entries, the first naming
the stale record of `crates/flui-rendering/ARCHITECTURE.md`, and the notification transport
entry's "Who it hurts"), and R19, W19 and the "Unverified" leader bullet of this spec.

### RC38

Built: `StickyRows` and `StickyRowsError` (`crates/flui-objects/src/sliver/sticky_rows.rs`):
the header indices, strictly rising (`try_new`), `header_of` and `header_after` by binary
search, so finding the header for an offset is a virtualizer query and an `O(log n)` search in
the headers. `band_parts.rs` lays a lazy sliver's pass out in one order and commits once: the
band's placed children (the list hands them over without the stuck header), then the pinned
residents outside the band (`PinnedChildren::lay_out`, whose place callback answers `None` for
the index the sticky rule takes), then the stuck header, settled outside the band through
`BandExtents::settle` (`virtualized_band.rs`, now `pub(super)`), placed by `child_paint_offset`
at the leading edge or pushed off by the next header, and shown last, so it paints over the rows
and is hit first. `RenderSliverList` and `RenderSliverVariedExtentList` take the mode
(`set_sticky_rows`), report the header's extent as `max_scroll_obstruction_extent`, add what a
header first measured or asked by the sticky step moves to their scroll-offset correction, and
name the header in `kept_outside_band` while its row is outside the band; the varied-extent list
also answers `reveal_offset`, a row's offset less its stuck header's extent, which the focusable
list's `row_offset` reads (`crates/flui-widgets/src/scroll/list_focus.rs`). `flui-view`:
`LazyMultiBoxRender::kept_outside_band`, `ListConfig::sticky_rows` (`ListConfig` is `Clone`, no
longer `Copy`), `VariedExtentConfig` as the varied-extent list's configuration, and
`.sticky_rows(..)` on `element::SliverList` (through `ListConfig::sticky_rows`) and
`element::SliverVariedExtentList`. The manager forms one `KeptOutsideBand` per service pass
(`sparse_children.rs`) from the held children and the kept index, before the reconcile; the
reconcile's carry-over and its mount, and the build admission, read it, and `retain_band` reads
its kept index and resolves the holds again after the reconcile. `flui-widgets`:
`.sticky_rows(..)` on `SliverList`, `SliverVariedExtentList` and `ListView` (the lazy forms),
`StickyRows` and `StickyRowsError` exported. The paragraph "A lazy element keeps one set of
children outside its band" of `crates/flui-view/ARCHITECTURE.md` states the set.

Decisions the spec left open, taken here:

- The kept set is resolved before the reconcile, as the task states, and also keeps whichever
  resident stands at the kept index: the kept index comes from the last layout, and a layout
  that ran after a keyed row was inserted above the header names the header's new index while
  its element still stands at the old one, so a set of elements alone evicted the header and
  mounted it again (`a_stuck_header_keeps_its_state_when_a_row_is_inserted_above_it` failed so
  before the change).
- The holds are resolved twice in a pass: before the reconcile for its carry-over, and again by
  the band eviction, since the reconcile's updates run `did_update_view`, which may take or drop
  a hold. ADR-0056 and the keep-alive documents ("resolved when eviction asks") stay as written.
- The reconcile mounts a view built for the kept index that claims no resident (a stuck header
  whose view type changed), as it mounts one in the band; any other unclaimed view outside the
  band is dropped.
- The stuck header is not one of ADR-0265's pinned children: a header that is both held and
  stuck is shown by the sticky step alone and announced by no other, as ADR-0265 §2 states. The
  pinned step leaving it out is an economy, stated in `band_parts.rs`'s module documentation:
  the sticky step's layout under the same constraints is answered from the pipeline's cache and
  its place and its showing come last, so the pinned step's layout of it changes nothing a reader
  sees (the survivor below).
- Only a focusable `ListView::varied_extent` list reaches a row below its stuck header. The
  semantics scroll into view, the focus reveal scope and the measured list's reach count no
  sliver's own obstruction; `docs/gaps.md` records it ("A reveal inside a list lands a row behind
  its stuck header"), and R20 links it.
- A `ListView::new` list (fixed extent, static children) takes the mode and does not honour it,
  as its documentation says; the fixed-extent list is outside R20.
- `GrowthDirection::Reverse` is not run: no harness kit here builds a reversed sliver cheaply.
- Pitfalls: three flutter/flutter issues found by search, titles only, are in R20.

Tests: harness rows (`crates/flui-objects/tests/harness/sticky_rows.rs`, `family_sticky_rows`,
each over the measured and the authored list):
`harness_sticky_row_stays_at_the_leading_edge_within_its_section` (header 0 drawn once at each
offset, inside the band and past it),
`harness_sticky_row_is_pushed_off_by_the_next_header`,
`harness_sticky_row_is_hit_before_the_row_it_covers`,
`harness_sticky_row_reports_its_extent_as_obstruction` (the viewport's sum; none with the leading
edge at the list's end or past it; `reveal_offset`; a fresh mount past the band whose header,
10 px longer than it was taken for, leaves the viewport's offset 10 px past the same list's
without sticky rows, the authored list at a count above its eager limit),
`harness_sticky_row_works_in_all_four_axis_directions`,
`harness_sticky_row_sticks_below_a_pinned_sliver_before_the_list` (an overlap of 30 px: header 0
sticks at its end, and header 100 sticks where the list's own offset would still stick header 0),
`harness_sticky_row_sticks_nothing_in_a_list_the_viewport_has_not_reached` (behind a filler 100
px and 900 px longer than the viewport at scroll 0: no obstruction, no header drawn, no kept
index), `harness_sticky_row_ignores_a_header_past_the_item_count` (headers at 0, 100 and five
times the count: header 100 sticks to the list's end, no panic),
`harness_the_list_without_sticky_rows_paints_and_hits_as_before`,
`harness_a_stuck_header_that_is_also_pinned_is_shown_at_the_sticky_offset` (a counting child laid
out once, at the sticky rule's offset, hit). Widget tests (`crates/flui-widgets/tests/sticky_rows.rs`
in `widgets_it`): `a_sticky_header_far_above_the_band_stays_built_and_painted` (on both lists, a
section of a thousand rows scrolled to its end: built, drawn, pressed, the row under it takes no
hit), `changing_the_sticky_rows_sticks_the_new_header` (on both lists: new rows stick header 400
and release header 0, no rows stick none),
`a_sticky_header_that_is_no_longer_current_is_released` (disposed once),
`a_focused_sticky_header_is_painted_and_hit`,
`a_stuck_header_outside_the_band_rebuilds_when_its_data_changes` (keyless rows, renamed),
`a_stuck_header_whose_view_type_changes_is_replaced_in_one_pass` (shown in the rebuild's frame,
the builder asked once for it), `a_stuck_header_keeps_its_state_when_a_row_is_inserted_above_it`
(keyed rows, `find_index_by_key`, mounted once),
`a_hold_taken_in_an_update_keeps_a_row_the_band_leaves` (a keyed row that holds in
`did_update_view` in the frame of a jump that leaves it, not disposed),
`revealing_a_row_stops_below_the_sticky_header` (Page Down to an unbuilt row of a focusable
varied-extent list), `a_sticky_header_is_read_before_its_sections_rows`,
`a_list_of_ten_thousand_sections_builds_only_its_window` (sections of forty rows, so the header
is the kept index: the builder asked only near the window and for the header, and the elements
those of the list without sticky rows mounted at that offset plus one row's). Unit tests in
`sticky_rows.rs`: `try_new_refuses_an_index_that_is_not_above_the_one_before`,
`a_row_belongs_to_the_last_header_at_or_before_it`. Element tests in `flui-view`
(`sparse_children/reconcile_tests.rs`, `sparse_reconcile_containment_matrix`), each passing a
kept set that names something: `the_kept_index_is_rebuilt_not_carried_over` (the builder asked
for the kept keyless resident and not its carried-over neighbour),
`the_kept_index_is_mounted_outside_the_band` (a view of another type replaces the resident at
the kept index outside the band), `the_band_eviction_spares_a_child_held_after_the_kept_set_formed`
(a host that is a lazy list, a hold taken between the kept set and `retain_band`). The gallery
page of `SliverVariedExtentList` gains a story of sticky sections.

Checks:
`cargo fmt --all`; `cargo clippy -p flui-objects -p flui-view -p flui-widgets -p
flui-gallery --all-targets -- -D warnings`: clean. `cargo test -p flui-objects`: 18 unit, 66
`render_object_harness` (1 ignored; `family_sticky_rows` runs ten rows), 2 more and 20 doc
tests passed. `cargo test -p flui-view`: 40 unit (`sparse_reconcile_containment_matrix` runs
six rows), 1 `error_view_recovery`, 8 perf, 114 `main`, 16 more and 25 doc tests (53 ignored)
passed. `cargo test -p flui-widgets`: 37 unit, 2 `image`, 1 `nested_scroll_ui`, 31 perf, 1
routable, 388 `widgets_it`, 76 and 3 doc tests passed, after the merge of `main`. `cargo test -p
flui-gallery`: 22 `gallery_it` passed, `every_catalog_export_is_shown_or_classified` and
`every_page_opens_at_its_route_and_settles` among them. `tools/prose-check.sh` against the merge
base prints nothing. Heli, nextest and cargo-gamma were not used in this session;
`tools/preflight.sh --no-mutants`, over the branch and `--since fad2c7ce` (the merge of `main`
over 57c057ea, which `--since 57c057ea` refuses), lists no removed name still named and no
edited expectation; it ran without the mutation run, so the
mutations below were made by hand.

Mutations, made by hand. On the widget module: the kept index never passed to the manager,
caught by five tests (far above, released, rebuild, keyed, read before); the measured list's
`kept_outside_band` answering `None`, caught by eight; the varied-extent list's answering
`None`, caught by the far-above and the changed-rows tests; either list's update not setting the
sticky rows, caught by the changed-rows test (and the keyed test for the measured list); the
focusable list reading `item_offset` instead of `reveal_offset`, caught by the reveal test; the
kept set without the resident at the kept index, caught by the keyed test; a kept keyless
resident carried over, caught by the rebuild test; the band eviction reading the holds resolved
before the reconcile, caught by the hold test; the reconcile mounting only in-band views, caught
by the type-change test; the render object never dropping its kept index, caught by the released
and the keyed tests; the stuck header announced instead of shown, caught by the far-above and the
focused tests; every resident kept, caught by the released and the ten-thousand tests. On the
harness: the sticky step's settlement removed, caught by
`harness_a_stuck_header_that_is_also_pinned_is_shown_at_the_sticky_offset`; the measured list's
correction taken and dropped, and the authored list's `sticky_moves` not added, each caught by
the obstruction row's offset assertion; the overlap left out of the leading edge, caught by the
overlap row; the guard on a next header past the count removed, caught by the past-the-count row
(the offset index asserts); the end test `>=` made `>`, caught by the obstruction row; the
`remaining_paint_extent <= 0.0` clause of `StickyRows::stuck` removed, caught by
`harness_sticky_row_sticks_nothing_in_a_list_the_viewport_has_not_reached` (the unreached list
obstructs 20 px); the `placed.retain` that takes the stuck header out of the band step removed,
in `sliver_list.rs` and in `sliver_varied_extent_list.rs` each, caught by the leading-edge row
(header 0 drawn twice at scroll 0). On the element tests: the reconcile's carry-over not reading
the kept set, caught by `the_kept_index_is_rebuilt_not_carried_over` and
`the_kept_index_is_mounted_outside_the_band`; the reconcile mounting only in-band views, caught by
`the_kept_index_is_mounted_outside_the_band`; `retain_band` reading the holds of the kept set
instead of resolving them, caught by
`the_band_eviction_spares_a_child_held_after_the_kept_set_formed`. The
filter on the stuck header's index in `StickyRows::stuck` is equivalent: `header_of(first)` is at
most `first`, below the count once the leading edge is inside the list. Survives: the pinned
step's exclusion of the stuck index removed (`band_parts.rs`, the module documentation and the
pinned step's comment). The pinned step then lays the header out and announces it, and the
sticky step lays it out again under the same constraints, which the pipeline answers from its
cache, places it and shows it; a slot both announced and shown publishes once, so nothing a test
reads changes.

Files outside the task's list: `crates/flui-objects/src/lib.rs` and `sliver/mod.rs` (exports),
`crates/flui-objects/ARCHITECTURE.md` (the stuck header in the paragraph on the shown record),
`sliver/sliver_tree/mod.rs` (a comment naming what the focusable list reads),
`crates/flui-objects/tests/render_object_harness.rs` (the family and the coverage table),
`crates/flui-view/src/element/mod.rs` (the export), `sparse_children/reconcile_tests.rs` (the
kept set its calls take, and the three element tests),
`crates/flui-widgets/src/scroll/list_focus.rs`, `scroll/mod.rs` and `lib.rs`,
`crates/flui-widgets/tests/main.rs` and `sticky_rows.rs`, the gallery page and
`examples/gallery/coverage.toml` (`StickyRows`, `StickyRowsError` under `support`),
`changelog.d/render-coverage-sticky-rows.md`, `docs/gaps.md` (the reveal entry, and the tree
sliver entry's name of what the focusable list reads), ADR-0265 (§2 and its confirmation name
the stuck header as the sticky rule's, and a decision driver points there), and R20's bullets,
acceptance list and pitfalls.

### RC13

Built: six entries in "Mapping decisions" of `crates/flui-objects/ARCHITECTURE.md`, one for each
row of design.md's "Covered by a different design": "Assistive activation is a semantics action
of the detector, not a handler object", "Nested scrolling is a connection chain, not an overlap
pair", "The performance overlay is a node the runtime composes", "A sibling barrier is a
semantics annotation", "Tap regions have no surface object" and "A proxy box is a one-child
`RenderBox`, not a base object". Every test they cite is found by `rg -n 'fn <name>'` at the
head.

R18's six behaviours against ADR-0209, read from the tests:

- Several inner scrollables under one header: §7, the new
  `two_kept_alive_bodies_under_one_header_scroll_apart` (two lists in an `IndexedStack` under one
  `CollapsingHeader`), with `shared_connection_hears_a_sequence_once`.
- A header that returns on an inner scroll, and its snap: §1 and §9,
  `collapsing_header_expands_first_or_last`, `collapsing_header_snaps_to_an_extent` and
  `a_floating_header_returns_on_a_scroll_of_its_nested_body`; the floating header's shortfall is
  the existing gap "A floating header hears a nested scroll only once the nested scrollable
  reaches its start".
- Overscroll at the boundary: §5 and §6, the new
  `a_bouncing_list_at_its_edge_overscrolls_itself_and_not_the_list_around_it`, with
  `contained_scrollable_keeps_its_remainder` and
  `nested_fling_bouncing_parent_at_extent_absorbs_before_grandparent`. A drag remainder never
  takes a bouncing ancestor past its extent and the ADR does not say whether it should: the new
  gap "A drag at a nested scrollable's edge never stretches the scrollable around it".
- A fling handed across the boundary: §4, the new
  `a_fling_handed_across_the_boundary_keeps_its_speed` (the residual within 10% of the inner
  list's last whole frame, the outer list's first moving frame within 10% of the residual), with
  `collapsing_header_inherits_the_fling_across_its_collapse` and
  `fling_handoff_inherits_sequence_across_three_levels`. Neither list moves in the frame after
  the crossing: the new gap "A fling handed to the scrollable around it stands still for a
  frame".
- A snapping header under a pull to refresh: design.md found no section; §1 names both release
  decisions ("refresh past threshold, snap") at `released`, and §5, §6 and §9 give the order. The
  new `a_snapping_header_under_a_pull_to_refresh_settles_and_refreshes` holds it under both
  remainder presets: the contact that opens the header stays latched to it and the next one pulls
  the indicator, or under `AtEdgeWithinSequence` the same contact pulls it. No gap.
- No hand-wired overlap pair: §1 and §7, `collapsing_header_collapses_before_or_after_the_content`
  and `collapsing_header_reveals_focused_row_from_tab_and_assistive_request`.

A third gap entry, "No tap regions", backs the tap-region entry, which can cite no test until
RC15 builds tap regions; RC15 removes it. The `†` rows #59440, #31898 and #22393 were not
corrected: GitHub access to flutter/flutter is not enabled in this session, so the threads were
not read.

Each new test was seen failing with the line it pins broken by hand, then restored:
`owner.to_physical(residual.velocity)` halved in `ScrollOwner`'s hand-off fails the fling row
(residual 379 against 786 px/s); `RenderIndexedStack::hit_test` sending every hit to child 0
fails the two-bodies row (the pull on the second tab moves the hidden first list, the header
stays at 56); the leaf's drag clamped to its extents in `ScrollOwner::drag` fails the bouncing
row (furthest 0); `RefreshIndicator::released` ending the pull without a refresh fails the
refresh row ("the release refreshes once"), and `HeaderModel::rest` returning at once fails it
("settles collapsed, at 96").

Checks: `cargo fmt --all --check` and `cargo clippy --locked --all-targets -p flui-widgets --
-D warnings`: clean. `cargo test --locked -p flui-widgets --test widgets_it
contracts::nested_scroll_channel`: 1 passed (122 rows). `cargo test --locked --no-fail-fast -p
flui-widgets`: 35 unit, 2 `image`, 1 `nested_scroll_ui`, 31 perf, 1 routable, 324 `widgets_it`,
75 and 3 doc tests passed.
`tools/prose-check.sh` against the merge base prints nothing. Typos, taplo and lychee are not
installed in this session; the links the change adds were resolved by hand against the files and
headings they name. `tools/preflight.sh --no-mutants`: no removed or renamed name still named, no edited
expectation; the mutation run was not made, since cargo-gamma is not installed.

Files outside the task's list: `crates/flui-widgets/tests/contracts.rs` (the four rows of
`nested_scroll_channel`) and `crates/flui-widgets/tests/collapsing_header.rs`, where the two
header rows sit beside the screen they build on.

### RC33

Built: `crates/flui-widgets/src/overlay/placement.rs`, exported from the crate root:
`PlacementSide`, `PlacementAlignment`, `NoFit`, `Placed` (`offset`, `side`, `covers_anchor`),
`AnchoredPlacement` (`new`, `fallback`, `alignment`, `gap`, `margin`, `no_fit`; `limit`,
`place`), `PlacementMemory`, `PlacementArea` (`of`) and the delegate `AnchoredLayout`. `limit`
is the room of the roomiest listed side under `NoFit::Shrink` and the area less the margin under
`NoFit::Overlap`; `place` keeps `current` while the child still fits there unless a side listed
before it holds the child with `FLIP_BACK_SLACK` (16) to spare along its axis, else takes the
first listed side with room, else the roomiest, then clamps into the area less the margin, a
child larger than it standing at the area's start (the right in right-to-left text), and
computes `covers_anchor` from the rectangles. `AnchoredLayout` limits the child to `limit`,
reads the memory before `place` and writes the side after it, and leaves the memory out of
`should_relayout`. `PlacementArea::of` depends on `view_padding` and `view_insets` of the
nearest `MediaQuery` and takes `view_insets + padding()`. The popup menu's own delegate and the
selection toolbar's `ToolbarLayout` are deleted: `MenuPanel` builds `AnchoredLayout` with below
then above, a start alignment and `NoFit::Overlap`, its state holding the memory; the toolbar's
look is built by a stateful `PlacedToolbar` whose state holds the memory, with above then below,
gap and margin 8 and `NoFit::Overlap`.

Decisions the spec left open, taken here:

- `limit` and `place` take the reading direction, which the proposed signatures left out: the
  room on `Start` is the left or the right of the anchor. The room of one side stays private, and
  `Placed` has no `anchor_in_area`: no caller reads either.
- The alignment along a side is `PlacementAlignment` (`Start`, `Center`, `End`). A start or end
  alignment hangs from the anchor's other edge where the child would run past the area: that is
  the menu's horizontal flip at a window edge, which its placement row
  ("a click by the right edge flips left") pins and which a shift into the area alone would not
  give.
- The toolbar placed against two anchor points, the top of the start's line and the bottom of
  the end's line, with a gap of 8 over and 32 under. Its anchor is now one rectangle between the
  two points, reaching 24 further down for the handle under the end, with one gap of 8. A
  toolbar is centred between the x of the selection's two ends rather than over its start, the
  changelog's "Changed" line.
- The remembered side is given back: a side listed before the current one takes the child back
  once it has 16 to spare. The deleted toolbar delegate went back over the selection as soon as
  it fitted; the menu, whose anchor does not move while it is open, changes only when its window
  does.
- A child with room on no side goes on the roomiest listed side, compared by the area of each
  room, the earlier on a tie. The menu and the toolbar went to their second side before.
- `covers_anchor` is computed: the child's rectangle overlaps the anchor's interior, a
  zero-size anchor (the menu's pointer) included. A child with room on no side that ends in the
  gap covers nothing and says so.
- A dry baseline query of `RenderCustomSingleChildLayoutBox` calls `position_for_child` too,
  which writes the memory; the delegate cannot tell it from a layout without a hook in the frozen
  `flui-rendering`, so it is the `docs/gaps.md` entry "A dry baseline query of an anchored
  placement writes the side it remembers".
- `NoFit::Shrink` is the default of `AnchoredPlacement::new`, so a caller asks for a covered
  anchor by name.
- The tests are integration tests (`crates/flui-widgets/tests/anchored_placement.rs`), as the
  Definition of Done asks, in place of a test module beside `placement.rs`.
- `a_placement_stays_above_the_keyboard` runs on `HeadlessHost`: a scenario `Tester` window has
  no keyboard inset, which the ADR-0400 entry of `docs/gaps.md` lists.
- `PlacementArea::of` takes the window's insets off the overlay's edges: an overlay that does not
  reach a window edge under a `MediaQuery` still carrying its inset loses room, the `docs/gaps.md`
  entry "An anchored placement takes the window's insets off an overlay that does not reach the
  window's edges".

Tests (`crates/flui-widgets/tests/anchored_placement.rs`):
`a_placement_takes_its_preferred_side_when_it_fits` (each of the four sides, with gap 4),
`a_placement_falls_back_in_order` (below and after without room, over taken; after taken over
over), `a_placement_shifts_to_stay_inside` (margin 8 at both edges; a negative, NaN or infinite
gap and margin are none; an area narrower than twice the margin is its middle line),
`a_placement_does_not_flip_back_and_forth_at_the_threshold` (room 49 and 51 alternated, the side
kept; 15 to spare kept, 16 taken back; the first listed side kept with 1 to spare; along x,
after the anchor with 1 to spare not taken back and with 16 taken; afresh, the preferred side;
an unlisted current side not
kept; a child taller than the room by 1e-6 fits, by 1e-5 does not),
`a_placement_keeps_its_side_across_a_rebuild` (`Tester`: an anchor moved by a signal keeps the
child over it, 16 to spare takes it back under, a new placement lays it out again, a fresh mount
goes under), `a_placement_mirrors_in_rtl` (both sides and both edge alignments in both
directions, the flip at the left edge, the limit on `Start` right-to-left, a mounted child
following a change of direction),
`a_placement_of_a_child_larger_than_the_area_is_finite` (the area's start in both directions,
infinite and NaN sizes and anchors, an unbounded area, inside the area for anchors in and out of
it), `a_placement_that_shrinks_fits_on_its_roomiest_side` (`Shrink` the default, the limit, and a
mounted child of 1000 held to 384 by 168 at 8, 124),
`a_placement_that_overlaps_reports_that_it_covers_its_anchor` (the limit with and without a
margin), `a_placement_stays_above_the_keyboard` (a docked keyboard 100 tall, a bottom safe area
100 tall, a keyboard 100 tall over a bottom safe area 100 tall, a keyboard and a safe area that
rise after mount, a keyboard taller than the window, and none).
Through the widgets: `contracts::context_menu_area` gains
`the_menu_keeps_clear_of_the_safe_area_and_overlaps_on_the_roomier_side`,
`the_menu_keeps_its_side_until_its_preferred_side_has_room_to_spare` (the window grown under an
open menu) and `the_menu_keeps_its_side_across_the_rebuilds_a_keyboard_causes` (`HeadlessHost`:
a keyboard rising and falling under a menu assistive technology opened, each move rebuilding
the menu), and `contracts::selection_menu` gains
`the_toolbar_centres_over_the_selection_and_keeps_clear_of_the_safe_area` (centred between the ends of "beta";
a top safe area puts it 32 under the line; room on neither side keeps its height at the safe
area's top) and `the_toolbar_goes_back_over_the_selection_once_it_has_room_to_spare` (a scroll
under, 4 to spare kept under, 20 to spare back over). The earlier rows of both and of
`contracts::selection_area_menu` pass unchanged.

Each rule was broken by hand once, the file restored after each run (`cargo test -p
flui-widgets --test widgets_it` with the module's or the contract's filter), each caught:
the side given back without the 16 to spare (`a_placement_does_not_flip_back_and_forth_at_the_threshold`,
`a_placement_keeps_its_side_across_a_rebuild`, `contracts::context_menu_area`,
`contracts::selection_menu`); never given back (the same four); a slack of 15
(`a_placement_does_not_flip_back_and_forth_at_the_threshold`); the fit strict, and the fit
without its tolerance (the same); the two `End` alignments swapped (`a_placement_mirrors_in_rtl`);
`End` read left to right (`a_placement_mirrors_in_rtl` and two more); the gap and margin taken
raw, and no middle line for a narrow area (`a_placement_shifts_to_stay_inside`); crossed edges
kept (`a_placement_stays_above_the_keyboard`, the keyboard taller than the window); `Overlap` the
default (`a_placement_mirrors_in_rtl`, `a_placement_that_shrinks_fits_on_its_roomiest_side`); the
delegate's width limit dropped (`a_placement_that_shrinks_fits_on_its_roomiest_side`); the
padding left out of the area, and the area depending on the padding alone
(`a_placement_stays_above_the_keyboard`); each term of `should_relayout` dropped: the placement
(`a_placement_keeps_its_side_across_a_rebuild`), the area (`a_placement_stays_above_the_keyboard`)
and the direction (`a_placement_mirrors_in_rtl`); the roomiest side taken as the first
(`a_placement_that_shrinks_fits_on_its_roomiest_side`,
`a_placement_that_overlaps_reports_that_it_covers_its_anchor`, `contracts::context_menu_area`).
Through the widgets: the menu's and the toolbar's `PlacementArea::default()` for
`PlacementArea::of`, a new `PlacementMemory` on each build, and `NoFit::Shrink` for `Overlap`,
each caught by `contracts::context_menu_area` or `contracts::selection_menu`; the toolbar centred
on the selection's start, and its anchor without the handle's clearance, each caught by
`contracts::selection_menu`. The menu's new memory on each build survived the first run (a
window resize lays the menu out again without building it) and is caught by
`the_menu_keeps_its_side_across_the_rebuilds_a_keyboard_causes`, added for it. The earlier rules
of the first round (the current side never kept, no fallback but the roomiest, no shift into the
area, the start alignment and the fallback above of the menu, the margin, gap and fallback below
of the toolbar, `covers_anchor` always false, the non-finite guards) were broken by hand at
`416d8194` and caught. For the second round's rows: the flip-back allowed past the current side,
caught by `a_placement_does_not_flip_back_and_forth_at_the_threshold`; the area taking
`view_padding` whole, and depending on the insets alone, each caught by
`a_placement_stays_above_the_keyboard`; the spare along x read as a height, caught by
`a_placement_does_not_flip_back_and_forth_at_the_threshold`. cargo-gamma is not installed in this session, so no mutation run was made.

Checks: `cargo fmt --all`; `cargo clippy -p flui-widgets -p flui-material -p flui-cupertino -p
flui-gallery --all-targets -- -D warnings`: clean. `cargo test --no-fail-fast` of the same four:
`flui-widgets` 38 unit, 3 `image`, 3 `image_async`, 4 `image_network`, 1 `nested_scroll_ui`, 31
perf, 1 `routable_ui`, 398 `widgets_it` and 76 doc tests passed; `flui-material` 8 unit, 23
`material_it`, 12 perf, 47 doc tests; `flui-cupertino` 6 `cupertino_it`, 3 perf, 12 doc tests;
`flui-gallery` 22 `gallery_it`, among them `every_catalog_export_is_shown_or_classified` with the
eight names under `support`. `tools/prose-check.sh` against the merge base prints nothing.

Searches: `rg` for the menu's old delegate finds nothing in the repository, and
`rg 'ToolbarLayout' crates/` finds nothing; `rg 'anchor_in_area'` finds only this record; the
room of one side is the private `room_inside`.

Files outside the task's list: `crates/flui-widgets/src/overlay/mod.rs` and
`crates/flui-widgets/src/lib.rs` (the module and the exports), `crates/flui-widgets/tests/main.rs`
(the module), `crates/flui-widgets/tests/context_menu_area.rs`,
`crates/flui-widgets/tests/selection_menu.rs` and `crates/flui-widgets/tests/contracts.rs` (the
widgets' placement rows), the doc of `ContextMenuArea` in `context_menu.rs`, the doc of `toolbar` in `editable_text/handles.rs` and
`selection_area/menu.rs`, the menu paragraph of `crates/flui-widgets/ARCHITECTURE.md`,
`examples/gallery/coverage.toml` (the eight names under `support`: none is a view),
`changelog.d/render-coverage-anchored-placement.md`, `docs/gaps.md` (the floating keyboard
clause of "No text input on mobile and the Web", and the entries "An anchored placement takes the
window's insets off an overlay that does not reach the window's edges" and "A dry baseline query of an
anchored placement writes the side it remembers") and W23 of `design-beyond.md`.

### RC36

Built: `crates/flui-objects/src/layout/tracks.rs` with `TrackSize` (the six variants, the
`serde` derive and the `max`/`min` builders of the deleted `TableColumnWidth`), `resolve` (the
three passes `RenderTable` ran itself, the third in two rounds) and `intrinsic_extent` (the sum the table's intrinsic
widths take). Both answer a content track through one closure, `query(track, kind)`, which
`RenderTable` answers with the widest cell of the column. `table_column.rs` is deleted, and
every user moves to the new name: `RenderTable`, `Table`, the re-exports of `flui_objects`,
`flui_widgets`'s prelude and `flui_sdk::rendering::objects`, `DataColumn::column_width` in
flui-material, the gallery's table page, and the two unreleased fragments:
`changelog.d/claude-project-thread-wzs1nq.md` names `TrackSize`, and
`changelog.d/widgets-one-path.md`, which ships in the same release as the rename, names
`TrackSize` (formerly `TableColumnWidth`). `rg TableColumnWidth` over `crates/`, `packages/`,
`docs/`, `changelog.d/`, `src/` and `examples/` finds it only in this spec, in
`changelog.d/render-coverage-tracks.md` and in that "formerly" note.

One defect fixed beside the move: `RenderTable::compute_dry_layout` answered `Size::ZERO` for any
row holding a baseline-aligned cell. It now lines the cells' dry baselines up as
`perform_layout` lines their baselines up, so its answer is the layout's size.

Decisions the spec left open, taken here:

- `resolve` takes the parent's minimum and maximum, not one available extent, since the table
  grows to its minimum when no column flexes and toward it when the maximum is unbounded.
- `resolve` takes no gap: the table has none, so a gap would be a parameter no caller sets
  above zero and no test pins. RC41 adds it with the grid's rows; W21 says so.
- `resolve` takes the tracks as an iterator of references, so the table no longer clones each
  column's `TrackSize` (a boxed combinator allocated on every clone) per pass.

`crates/flui-sdk/tests/surface.rs` changes two lines: the `use … as _` that pins the re-export
and the expected `pub use flui_objects::TableColumnWidth;` line. The old expectation names the
type this task deletes, so it is the record the rename makes untrue, not a check moved to pass.

Tests: the cases joined to `harness_table_resolves_each_column_width_kind` ("the combinators
fold their operands' flex", "one operand's flex passes through a combinator", "a flexing column
wider than its share keeps its width", "an unbounded width") and to
`harness_table_shrinks_columns_to_their_minimums_and_stacks_rows`, now a table of seven cases
that each also check the intrinsic widths, the dry layout (equal to the layout's size), the
minimum intrinsic height at the maximum width and the dry baseline ("flexing columns shrink
first, in proportion", "the widest cell of a later row", "cells whose height follows their
width", "baseline cells whose height follows their width", "combinators over a content
column", "a fraction keeps its share in a shrink"). The two area cases lay out `AreaLeaf`
cells, which keep their area, so each prediction depends on the column widths, and whose
intrinsic widths read the height they are asked at. The baseline row of
`harness_table_lines_baseline_cells_up_and_grows_the_row_below` also checks its dry layout. `fractions_are_clamped_to_zero_and_one` (1.5 and -0.5) replaces the unit test that
moved with the code into `tracks.rs`.

Mutations, made by hand over `resolve`, `TrackSize::extent`, `combine_flex`,
`intrinsic_extent` and the table's `widest_cell`, 40 in the first round, each run against `cargo test -p
flui-objects --lib --test render_object_harness`. Caught before the new cases: a fixed width of
zero, a flex column without its flex, a fraction without its factor, an intrinsic column without
its flex or asking only the maximum, `max` and `min` folding the other way, the floor taken
from the maximum, the unflexed sum counting the flexed columns, no grow pass, a target always the
minimum, the remaining width not reduced by the unflexed, the flex share ignoring the flex, no
grow toward the minimum or without the division, no shrink pass, the equal shrink skipped, taking
the whole deficit, never stopping at a floor or never counting a column out, a sum of cells in
place of the widest, and the clamp's upper bound (by the unit test). Survived
and now caught by the new cases: a fraction of an unbounded width taken as infinite, a target
always the maximum ("an unbounded width"); the flex folds of `max` and `min` reversed or taking
the first operand, and either operand's lone flex dropped (the two combinator cases); a flexing
column always set to its share, and the table width not raised by the grow ("a flexing column
wider than its share keeps its width"); the proportional shrink skipped, taking the whole
deficit, never stopping a flexing column at its floor, or not carrying the remaining flex ("the
flexing columns shrink first, in proportion"); the intrinsic width as the widest column and not
the sum (the intrinsic widths of "shrink past the maximum"); a cell index without its row stride
("the widest cell of a later row"). Equivalent: the table width not set to the minimum after the
grow without flex, since it only feeds the shrink's `total > max_extent`, false for both the
minimum and anything below it; and the flexing column not counted out of the equal shrink when it
reaches its floor, since that count is only the first round's divisor, each later round recounts
the columns with room, and an equal shrink clamped at the floors ends at the same widths whatever
the size of its first step. After the first review, a second round of eight, each caught by the cases of
`harness_table_shrinks_columns_to_their_minimums_and_stacks_rows`: the `Min` and `Max` arms of
the cell-width closure swapped in `perform_layout`, `compute_dry_layout` (dry layout 80 by 60
for 100 by 40), `compute_min_intrinsic_width`, `compute_max_intrinsic_width`,
`compute_min_intrinsic_height` (45 for 40) and `compute_dry_baseline` (60 for 40); `widest_cell`
asking at a height of 0 in place of an unbounded one. The clamp's lower bound (`min(1.0)` for
`clamp(0.0, 1.0)`) is caught by `fractions_are_clamped_to_zero_and_one`.
After the second review, a third round of eleven, each caught: the content operand of a `max` or
a `min` asked for the maximum or the minimum in place of the kind asked, four mutations, and a
fraction's floor taken against the minimum width ("combinators over a content column" and "a
fraction keeps its share in a shrink"); in `compute_dry_layout`, the fix taken out (the row
answered 0 by 0 again), the cell's dry baseline not asked, the descent below the baseline
dropped, the baseline row never marked, the row not grown to the ascent plus the descent (the dry layout of
`harness_table_lines_baseline_cells_up_and_grows_the_row_below`), and a baseline cell with no
baseline not counted ("baseline cells whose height follows their width").

Checks: `cargo fmt --all`; `cargo clippy -p flui-objects -p flui-widgets -p flui-sdk -p
flui-material -p flui -p flui-gallery --all-targets -- -D warnings`: clean. `cargo test
--no-fail-fast` per package: flui-objects 18 unit, 66 harness (1 ignored), 20 and 2 doc;
flui-sdk 4 unit, 1 `compiler_guards`, 10 `surface`, 2 doc; flui-material 8 unit, 23 `main`, 12
perf, 47 doc; flui-widgets 38 unit, 2 `image_target`, 1 `nested_scroll_ui`, 31 perf, 1
`routable_ui`, 388 `main`, 76 and 3 doc; flui-gallery 22 `main`; flui 2 unit, 13 `main` (4
ignored, GPU), 1 `wasm_consumer`, 15 and 7 doc passed. flui's `thread_boundary_ui` fails 4 of 34
trybuild cases (one of flui-animation, three thread-boundary cases) on a `help:` snippet of
`$RUST/core` that rustc prints only with the `rust-src` component, which this session's
toolchain lacks; none names a table. `tools/prose-check.sh` against the merge base prints
nothing. Heli, nextest and cargo-gamma are not installed in this session. After each review
round, clippy over the crates it touched (flui-objects, and flui-material after the first) is
clean and their tests pass at the counts above, and flui-gallery's 22 after the dry-layout fix.

Files outside the task's list: `crates/flui-objects/src/layout/mod.rs` and `src/lib.rs` (the
module and its re-export), `crates/flui-objects/tests/harness/layout_geometry.rs` (three
table tests and the `AreaLeaf` cell), `crates/flui-widgets/src/lib.rs` (the prelude), the gallery's
`examples/gallery/src/pages/widgets/layout/table.rs`, and W21 of design-beyond.md and "Track
sizing" of design.md, which named the deleted file.

### RC41

Built: `crates/flui-objects/src/layout/grid.rs` with `RenderGrid`, `GridParentData` and
`MAX_GRID_TRACKS`, and `crates/flui-widgets/src/layout/grid.rs` with `Grid` and `GridCell`, both
exported from `flui-widgets`' root and prelude. The first step held: `GridParentData` is defined
in `flui-objects`, a `RenderBox` with `type ParentData = GridParentData` mounts and lays a child
out at the cell it names (`harness_grid_places_a_child_at_the_cell_its_parent_data_names`), and
`GridCell` writes it through `ParentDataView` (`a_grid_cell_places_its_child_and_moves_it_when_it_changes`).
The track sizing is `tracks::resolve` and `tracks::intrinsic_extent`, which take the gap between
tracks as a parameter; `RenderTable` passes 0, and its rows pass unchanged. The gap is pinned by
`harness_grid_shares_free_space_among_fraction_tracks` (a column gap of 10 and a row gap of 20
taken from the room the flex tracks share, and a minimum grown into after the gap) and by the
intrinsic widths of `harness_grid_intrinsics_match_its_layout`. `TrackSize` gains
`reads_content` and `flexes`, crate-private, which the grid's placement and its unbounded check
read.

Decisions the spec left open, taken here:

- A spanning child's excess goes to the spanned content tracks: the share is the excess divided
  by the spanned tracks that can grow (content or flex), and a flex track's share is dropped,
  since a flex track has no content floor and grows only with the free room. W21's "or among all
  of them when none can" is not built: a child that spans no content track is not measured and
  overflows its cell when it is wider, because a fixed or fraction track keeps the size it
  states. W21 of design-beyond.md now states the rule as built.
- A cell that names only a column starts in row 0, and one that names only a row starts in
  column 0; both are placed with the explicit cells, before the unplaced children.
- A track whose `TrackSize::flexes()` is true (a `Flex`, an `Intrinsic` with a flex, a
  combinator over either) on an axis whose maximum is unbounded is the layout error
  `RenderError::unbounded_constraint("RenderGrid")`, implicit tracks included.
- Two overlapping explicit cells are `RenderError::contract_violation`, whose fields are static,
  so the indices of the two children are in a `tracing` warning only
  ([gaps](../../../gaps.md#a-grids-refusal-of-overlapping-cells-does-not-name-the-two-children-in-its-error)).
- `MAX_GRID_TRACKS` (65 536) bounds the tracks on each axis, declared and implicit: a grid that
  declares more, or a cell or span reaching past it, is a contract violation, so an index an
  application computed wrongly does not allocate without bound. An unplaced span is checked
  before the cursor adds it to a column: a span of `usize::MAX` after another unplaced child
  overflowed that sum (a debug panic, "attempt to add with overflow"), which the case of
  `harness_grid_refuses_a_cell_past_its_track_limit` shows when the check is taken out.
- A child's intrinsic extent that is not finite counts as zero, so one child asking for
  unbounded room does not stretch its tracks (R21's last pitfall).
- A `Fraction` is a share of the axis's maximum less its gaps (`tracks::room`), as CSS's `fr`
  shares what the gaps leave: two halves 10 apart under 100 are 45 each and fill the grid, where
  a share of the whole maximum overflowed it by the gap. The table passes no gap, so its
  fractions are unchanged. `TrackSize::Fraction`'s doc, `tracks.rs`, the grid's module doc,
  `Grid`'s doc and W21 state it.
- An axis whose tracks and gaps sum to a length that is not finite (a gap of `1e308` between
  three tracks, two tracks of `f64::MAX`) is `RenderError::contract_violation`, in the layout,
  the dry layout and the intrinsic sizes; the columns are checked where they are resolved, so
  the intrinsic height refuses them too. A child's offset is held to the finite range: a child
  aligned past a cell near the largest finite length sits at `f64::MAX`, and a NaN alignment
  leaves it at its cell's start. No cell, offset or size the grid publishes is infinite.
- A negative or NaN `Fixed` length or `Fraction`, and a flex factor that is negative or not
  finite, is zero in `TrackSize::extent`, the seam the table shares: no track resolves to a
  negative extent, so no child is offered a maximum below its minimum.
- `RenderGrid::inspect` writes the counts, the track lists and the implicit track (as `Debug`
  fields, as `RenderTable` writes its `TrackSize`), the gaps, the alignment (`alignment`, or
  `alignment_directional` with `x` standing for the start, as `GridParentData` reports its own),
  the text direction and the clip.
- The flow pass of the placement reads the named areas and only the flowed areas that reach
  past the cursor's row, which leave the list when the cursor moves to a later row. A row the
  cursor scanned from column 0 and found blocked at every column sends it to the lowest end of
  the areas that blocked it, since every row before that end is blocked alike: 400 columns
  blocked to the last row cost one jump, not 65 535 rows of probes. The overlap check among
  named cells stays quadratic in the number of children that name a cell.
- Under `TextDirection::Rtl` column 0 is the rightmost; a directional alignment resolves against
  the grid's direction, which `Grid` reads from the ambient `Directionality`.
- The grid clips through `OverflowClip` when a child lies outside it, so it joins the boxes of
  `crate::shown` and runs the shared row
  (`harness_grid_hits_and_publishes_a_child_only_where_it_paints`); `has_visual_overflow` is a
  layout fact of its configuration row.
- The harness seeds no parent-data type outside `flui-rendering` (`ParentDataSeed`, frozen): the
  grid rows mount without layout, write each `GridParentData` through
  `PipelineOwner::update_parent_data` and then lay out
  ([gaps](../../../gaps.md#the-render-object-harness-seeds-no-parent-data-type-defined-outside-flui-rendering)).
- The widget tests use `flui_testing::scenario::Tester`: AGENTS.md lists
  `flui_testing::tester::Tester` as deprecated.

Tests: R21's nine rows as R21 names them (`harness_grid_shares_free_space_among_fraction_tracks`,
`harness_grid_sizes_a_content_track_to_its_widest_child`,
`harness_grid_shares_the_width_of_a_spanning_child_among_its_tracks`,
`harness_grid_sizes_rows_after_columns`, `harness_grid_places_unplaced_children_in_row_order`,
`harness_grid_refuses_overlapping_explicit_cells`, `harness_grid_intrinsics_match_its_layout`,
`harness_grid_mirrors_its_columns_in_rtl`,
`harness_grid_of_flex_tracks_under_an_unbounded_axis_is_a_layout_error`), in
`crates/flui-objects/tests/harness/grid.rs` under the `render_object_harness` family `grid`, with
six more: `harness_grid_places_a_child_at_the_cell_its_parent_data_names` (the first step, a
span of 0, and a child aligned past its cell hit under the later child),
`harness_grid_shares_the_height_of_a_spanning_child_among_its_rows` (a named row span over two
content rows, and one past the declared rows),
`harness_grid_refuses_a_cell_past_its_track_limit`,
`harness_grid_refuses_tracks_and_gaps_past_the_largest_finite_length` (a gap of `1e308` and
tracks of `f64::MAX` on each axis, refused by the layout, the dry layout and every intrinsic
size, the height included, each on a tree of its own since a failed query marks the node; a
large finite sum that lays out; and children aligned past a cell of `1e308` or by a NaN
alignment, whose offsets and baselines stay finite),
`harness_grid_setters_report_what_they_change` and
`harness_grid_describes_its_tracks_alignment_and_direction` (every field of `RenderGrid::inspect`
and the spans and both alignments of `GridParentData`'s). The fraction row also lays out two
halves on each axis with their gaps, a content track with a flex grown into the free room and a
`min(40, content)` track, and negative and NaN lengths, a NaN fraction and flex factors that
are negative or infinite, each zero (`tracks.rs` holds the same for the table's path in
`invalid_lengths_and_flex_factors_are_zero`). The flex-tracks row also lays a fraction column out
0 wide under an unbounded width. The unplaced-children row also flows a child that spans two
rows, jumps a row blocked at every column to the lowest end of its blockers, does not jump a row
scanned from a later column, and places a child below 400 columns blocked to the last row. The
content-track row also lays a `RenderTable` out over the same tracks and three full rows of
cells, one of which shrinks from 90 to 20, and checks each child's offset and the width against
the grid's at a width where the content column takes its widest and one where it shrinks
(R21: "with no spans, the column widths are the ones `RenderTable` computes"). The intrinsics row
checks the dry layout and the dry baseline against the layout under five constraints, the
intrinsic heights at the laid-out width and at a tight width above the natural one (a box half
as tall as its column is wide), and at 120 for a flex column holding a wrapping paragraph, the
intrinsic widths against the layout's width at the widest and narrowest, and the baseline as the
upper paragraph's own plus its offset.
`RenderGrid` has its `render_object_harness` coverage row, its `configuration.rs` row and layout
fact, and its overflow keeper in `harness/shown.rs`. `flui-widgets`' `tests/grid.rs`, a module
of `tests/main.rs`: `a_grid_cell_places_its_child_and_moves_it_when_it_changes`,
`a_grid_updates_its_render_object_when_its_configuration_changes`,
`a_grid_puts_column_zero_at_the_start_edge_of_the_ambient_direction`,
`a_grid_reads_its_children_in_their_order` (the semantics nodes in child order against the cells'
order) and `a_grid_cell_spans_rows_and_an_equal_cell_lays_nothing_out` (`GridCell::row_span`,
and no node laid out after an equal tree replaces the root). `flui-testing`'s
`has_visual_overflow` reads a grid, and `overflow_probe`'s table holds a grid row. The gallery's `examples/gallery/src/pages/widgets/layout/grid.rs` shows `Grid` and
`GridCell` in three stories.

Mutations, made by hand one at a time over the new and changed lines (`grid.rs` and `tracks.rs`
in flui-objects, the `0.0` gaps `table.rs` passes, and `grid.rs` in flui-widgets), 78 in the
first round, the file restored after each, the flui-objects ones run against `cargo test -p
flui-objects --lib --test render_object_harness` and the flui-widgets ones against
`cargo test -p flui-widgets --test widgets_it grid::`. Caught at once: the gap left out of the
maximum, of the intrinsic sum or counted once per track; `Intrinsic` not reading its content; an
`Intrinsic` flex or a combinator's flex not flexing; a gap of 5 passed by the table to either
call; neighbours sharing an edge taken as overlapping; the overlap check skipped; an unnamed
column taken as 1; an explicit cell not widening the grid; each declared-limit check dropped or
moved to `>=`; the auto cursor reset to column 0 after a placement; a span that exactly fills
the row wrapped; either side of `within_limit` moved to `>=`; spanning children counted as
singles; the span sort skipped; flex tracks not counted as growable; a negative excess shared;
the unplaced spans not widening the grid; the unbounded check skipped or the rows' half
dropped; rows measured at an unbounded width, in layout and in the intrinsic height; the
intrinsic height's columns resolved for any width; the RTL mirror dropped; the directional
alignment resolved as LTR; the grid's default alignment ignored (by the widget update test);
children laid out tight in layout or in the dry baseline; the overflow answer dropped; the
lowest baseline taken; the cell's offset left out of either baseline; the two baselines
swapped; a gap that is not finite kept; the children hit from the first; `parent.column` not
described; each setter reporting nothing, the clip reporting paint only; in the widget,
`gap` setting one axis only, each line of `update_render_object` dropped, the cell's parent data
not written or reported as `NONE`, and the cell's alignment and column builders ignored.
Survived and now caught by the added cases: the minimum not reduced by the gaps (the fraction
row's grow case now has a maximum of 200, since a tight maximum shrank the mutant back); a
combinator over a content operand not reading its content (`max(10, content)`); an unnamed row
taken as 1 (a column-only cell above a second declared row, since an empty implicit row 0 has no height); a child's unbounded intrinsic width kept (a column whose other
child's widest is above its floor, which the shrink pass of an unbounded ideal would reach); the
content minimum taken as the maximum (no overflow at the narrowest width); the own-size check
of `hit_test` dropped (a hit past the narrow grid's edge). Removed: the finite guard of
`highest`, which no harness child can reach and no other box in the crate holds; a child's
baseline is published as the child reports it. Equivalent: the auto cursor stepping one column
past a blocking area in place of jumping to its end (it reaches the same first free run, only
in more steps); a spanning share added to every spanned track in place of the content tracks,
and spanning children over no content track taken onto the list (a track's content entry is read
only through `query`, which `TrackSize::extent` calls for an `Intrinsic` operand, so a share
given to a fixed, fraction or flex track is never read); `valid_gap` keeping a gap of `-0.0`
(`gap >= 0.0`), which compares equal to `0.0` and sums the same; in the widget, the text
direction left out of `create_render_object` (the element pushes the configuration through
`update_render_object` on every build, the first included, `push_config` in
`crates/flui-view/src/element/behavior.rs`).
Each survivor was run again after its case was added and is caught (six in a second round, and
the unnamed row once more after its first case placed the cell in an empty row of no height).

The review's fixes were mutated the same way, 22 mutants over their lines, the flui-objects ones
against the `grid` family: caught at once the flowed areas dropped from the search or cleared at
each new row, the rows counted by the smallest end, the finite check always passing or dropped
from the layout's width, its height, the intrinsic width or the intrinsic height, a fraction read
against the whole maximum in `tracks::resolve`, the intrinsic height's columns resolved from a
minimum of 0, each new `inspect` field dropped or renamed (the text direction, the clip, the row
tracks written as the columns, the implicit track, both alignments, both spans), and, in the
widget, `apply_parent_data` reporting `LAYOUT` for an unchanged cell (no node laid out after an
equal tree). Survived and now caught: the room of the rows and of the columns taken as the
whole maximum when a spanning child reads a fraction track (a span over a fraction track and a
content track, 10 apart, under 100), and `tracks::room` not clamped at zero (gaps wider than the
maximum). Equivalent: the flowed areas never pruned (the search reads more areas that cannot
overlap the cursor's row and finds the same run).

The fixes of the last review were mutated the same way, 14 mutants: caught at once the
columns' or the rows' finite check dropped, the NaN branch or the clamp of `finite_coordinate`
dropped, the jump taken from a row scanned from a later column, to the highest end or always,
and each of the five zeroed track values passed through raw. Survived and now caught: the
baselines of the layout and of the dry baseline summed raw (a child whose baseline is 1e300
below its top, in place of a paragraph's, whose small baseline rounds into `f64::MAX`).
Equivalent in result: the jump replaced by a step of one row, which only costs time; the grid
family runs in 6 s with it and 0.08 s without, the 400 blocked columns being the difference.

Files outside the task's list: `crates/flui-objects/src/layout/tracks.rs` (the gap,
`reads_content`, `flexes`) and `table.rs` (the zero gap), `src/layout/mod.rs` and `src/lib.rs` of
both crates (the modules and re-exports), `src/shown.rs` and `ARCHITECTURE.md` of flui-objects
(the grid among the keepers of `OverflowClip`, and a mapping decision for its parent data),
`tests/render_object_harness.rs`, `tests/harness/configuration.rs` and `tests/harness/shown.rs`
(the coverage row, the family, the configuration row and the overflow keeper),
`crates/flui-widgets/tests/main.rs`, `tests/overflow_probe.rs` and `ARCHITECTURE.md` of
flui-widgets (a grid row, and `GridCell` among the parent-data views),
`crates/flui-testing/src/widgets.rs` (`has_visual_overflow` reads a grid), the gallery page and
its registration in
`examples/gallery/src/pages/widgets/layout/mod.rs`, `docs/gaps.md` (two entries),
`changelog.d/render-coverage-grid.md`, W21 of design-beyond.md (the gap parameter and the rules as
built) and the "Unverified" bullet of design.md on a parent-data type outside `flui-rendering`,
now settled.

Checks: `cargo fmt --all`; `cargo clippy -p flui-objects -p flui-widgets -p flui-testing -p flui-gallery
--all-targets -- -D warnings`: clean. `cargo test --no-fail-fast` per package: flui-objects 19
unit, 67 harness (1 ignored), 20 and 2 doc; flui-gallery 22 `main`, with
`every_catalog_export_is_shown_or_classified` and `every_page_opens_at_its_route_and_settles`
over the new page; flui-widgets 38 unit, 2 `image_target`, 1 `nested_scroll_ui`, 31 perf, 1
`routable_ui`, 393 `main`, 76 and 3 doc passed; flui-testing 50 unit, 358 and 1 integration, 18
and 0 doc passed (2 and 1 ignored). The facade, whose `rendering::objects` and widget
roots take the new names by glob: `cargo clippy -p flui --all-targets -- -D warnings` clean, and
flui 2 unit, 13 `main` (4 ignored, GPU), 1 `wasm_consumer`, 15 and 7 doc passed; its
`thread_boundary_ui` fails the 4 trybuild cases RC36 records (one of flui-animation, three
thread-boundary cases), none of which names a grid. `tools/preflight.sh --no-mutants` finds no
removed name still named and no edited expectation. `tools/prose-check.sh` against the merge base
prints nothing. Heli, nextest and cargo-gamma are not installed in this session, so the
mutations above were made by hand.

### RC14

Built:
[ADR-0424](../../../adr/ADR-0424-a-tap-is-classified-against-the-regions-on-the-path-of-its-down-by-the-binding.md),
`Proposed`. Of its thirteen options it takes the first: one registry the gesture binding owns,
a record of each contact written once from the answer of its down's hit test, a consuming
region as a hold in the arena, liveness read from the frame on screen, a popup route that is
either modal behind its barrier or dismissed by a region, and one door for an
assistive activation. 0422 and 0423 are free on `main` and held by two branches not merged
yet (`project-thread-65urub-display-size`, `project-thread-65urub-paint-states`), so the
record is 0424. ADR-0208 and `docs/gaps.md` are untouched; both change at acceptance, and the
ADR names ADR-0208 §2 rule 4 under `Related:` until then.

Settled from the code at 6a8a479d:

- **A hold and the raw listeners.** A hold cancels no `Listener`. `Resolution` has three
  values and only `Claimed` reaches `feeder.hand_off()`
  (`crates/flui-interaction/src/gesture/arena/entry.rs:38`, `:591`). A hold whose discrete
  rivals lost at admission and that is left alone wins with `Resolution::Default`, when the
  deferred resolutions drain after the close of the down (`arena/mod.rs:2871`), not at the
  up. `HoldGestureRecognizer::accept_gesture` is empty (`recognizers/hold.rs:261`), and a
  member joined through `ArenaMembership::join` has no feeder (`recognizers/contact.rs:86`).
  The bullet left "Unverified"; `a_consumed_outside_tap_cancels_no_listener` still pins it.
- **Which member stopped a fling.** The arena's public surface names no role:
  `is_held_on_down` is private to `entry.rs` (`:477`), `GestureArena::is_held`
  (`arena/mod.rs:2762`) is the sweep hold of a contest, and `GestureObservation::Joined`
  (`gesture/observer.rs:280`) carries no role. `main` also has a second producer of a hold
  that ADR-0208 §2 rule 4 does not name, the double tap's bounced down
  (`recognizers/double_tap.rs:110`). The ADR decides: the arena answers, to its own crate,
  whether a member other than a given one holds the contact on its down; the binding asks
  once, before the close of the down, and latches the answer on the contact's record. The
  scrollable marking the contact through the registry is the alternative of owner decision
  8. The bullet left "Unverified".
- **A semantics node's render object.** A node records the render object that formed it, and
  configurations merged into it keep no identity
  (`crates/flui-rendering/src/pipeline/owner/semantics.rs:942`,
  `SemanticsNode::source_render_id`, `crates/flui-semantics/src/node.rs:209`). A region node
  records its host, readable only inside `flui-semantics` (`hosted_region`, `:219`), and an
  unbound node has neither, so the resolved invocation carries an optional render object and
  `flui-semantics` is one of RC32's crates. The bullet left "Unverified".
- **A semantic activation through `Tester`.** `Tester::try_semantics_action` exists
  (`crates/flui-testing/src/scenario/tester.rs:751`), reaches
  `PresentationState::dispatch_semantics_action` through the window's agent and answers the
  agent's error as `TestError::Agent`. The bullet left "Unverified".
- **A branch that is not shown.** `crates/flui-widgets/src/router/` holds no shell route and
  no branch. The hit test's gate `is_shown_box`
  (`crates/flui-rendering/src/pipeline/owner/hit_test.rs:100`) answers no for a child its
  parent's last layout did not place or its last paint left out. The bullet is rewritten and
  stays, and one is added for the paint order between two branches, which the scope rule
  reads and which was not traced through every multi-child object.
- **The binding's teardown.** `PointerSequences` removes a route in three functions: `detach`
  (`binding/pointer_sequences.rs:431`, one caller), `drain` (`:441`, two callers) and `admit`
  (`:425`), which drops whatever route its pointer had. A detached route with a contact
  reaches `finish_terminal_sequence` from the terminal arm, `supersede` and
  `drain_capture_losses`; `abandon_detached_sequence` runs only where no route was cached.
  `CachedPointerRoute` derives `Clone` and shares its capture by `Rc`. The two callers of
  `drain` deliver no event to a route; on a lifecycle pause the arena still tells its
  members.
- **The hit test of a down.** Its closure returns a bare `HitTestResult`
  (`binding/mod.rs:881`), empty when the tree could not answer
  (`crates/flui-runtime/src/ui_runtime/input.rs:902`), and an embedded surface is walked
  from its root (`crates/flui-runtime/src/presentation/embedded_surfaces.rs:103`).
- **The popup route.** Every modal route builds one entry, its barrier and its page
  (`crates/flui-widgets/src/navigator/modal_route.rs:1007`); the barrier absorbs, and a
  dismissible one pops on a tap (`:398`). `ContextMenuArea` is such a route
  (`crates/flui-widgets/src/popup_menu.rs:140`).
- **The agent protocol.** `EffectKind` is a closed union and `ErrorCode` an open one
  (`OPEN_UNIONS`, `crates/flui-protocol/tests/wire_schema.rs:295`).

What the ADR decides beyond the eight scenarios, each restated in W12 and R12:

- A popup route has two forms and one pointer dismissal, held in one field: modal behind its
  barrier, inside a scope, or dismissed by a region with no barrier
  (`PopupRoute::dismiss_outside(OutsideDismissal)`). `push_popup` keeps its signature, Escape
  and the dismiss node serve both forms, and ADR-0020 §6, ADR-0079, ADR-0226 and ADR-0330 are
  each named with what stays. `ContextMenuArea` moves to the second form in RC15, consumes
  as its barrier did, and closes when an ancestor scrolls. That what is under an open menu
  still scrolls and hovers is a driver, with Flutter's `RawMenuAnchor` and the HTML
  Standard's light dismiss as prior art.
- Liveness asks no navigator. It is the hit test's gate for "shown" and the paint order
  against the scopes on the path, both records of the last frame. A scope hides what is
  outside its subtree and painted before it, and never its own ancestors, so a region above
  the navigator stays live. The option of walking the currency of every enclosing page is
  weighed and rejected: history is written at a push, a frame before the route is built.
- The two reads are not public in `flui-rendering`, a frozen crate. The public reads of what
  the window shows (`presented_placement`, `presented_nodes`) pass `paint_walk_draws`, which
  answers no for a node awaiting layout, `hit_test_from` reaches the gate only as a probe at
  a point, and nothing public orders two branches. So RC15 is gated on decision 21 of
  [design.md](design.md), which asks for the two predicates by name.
- An activation is `Click` or `ShowContextMenu`. A region hears it as `Down`, `Up` and `Tap`,
  and no region stops it: nothing the spec builds could, since a route hides what is beneath
  it from assistive technology and a field does not consume. The door is
  `PresentationState::dispatch_semantics_action`, with its order written there once, and the
  testing kit calls it. The protocol gains no value, and decision 7 is rewritten.
- A region is its registration, and its cell owns its group, flag and callbacks
  (`TapRegionCell`); a contact's record lists members with the side each had at the down.
- An event carries the id of its contact and the buttons of its down.
- A route is taken out of `PointerSequences` only through `Removed::end`. A region's `Down`
  follows the route's dispatch of the down, an end during its delivery is told after the
  running callback returns, and the arm closes no arena for a contact that ended.
- A close tells regions as it tells arena members, in one step of the retirement.
- A down whose hit test was not answered builds no record, one whose path a hit-test panic
  cut answers nothing as outside, and a press on an embedded surface is inside the regions
  around the view that embeds it.
- Six points are left for acceptance, under "Open at acceptance" in the ADR: the two
  predicates, a scope beside what it does not cover, groups that nest, consume by button or
  platform, the ownership table as one record, and two stacked routes dismissed outside.

The trackers, read on 2026-12-08 from the public pages (`gh api` is refused for
`flutter/flutter` in a cloud session; the source is a clone in `.flutter/` at
`f452c9e27c91f76dd73ca2dceeee52d647147d54`, `tap_region.dart`, `raw_menu_anchor.dart`,
`menu_anchor.dart` and `popup_menu.dart`). Two rows of R12 were corrected against their
threads: #144221 records that the tap handler around the scrollable runs in place of the
child's, and #139555 is confirmed as the secondary-button report. #177992's thread does not
name its mechanism; #175606 does (a fake touch at the origin for scroll-to-top), and the ADR
cites both. Compose's popup source was read at branch `androidx-main` with no commit pin, and
its report is a forum thread. SwiftUI has no such primitive; its two reports are Apple forum
threads on `Menu` and `confirmationDialog`. The option beyond the familiar ones is the HTML
Standard's popover light dismiss (option 4).

Files outside the task's list: design.md (the ADR's link and row, the three producers, owner
decisions 6, 7, 8, 20 and 21, the frozen-crate cell of W12's row, the mapping row of
`RenderTapRegionSurface`, the "Unverified" bullets), design-parity.md W12, requirements.md
(R12, and R12 among the requirements gated in part) and, in this file, the rows of RC14,
RC15 and RC32, the order of the gated tasks and the blocks of RC15 and RC32.

Checks: `tools/prose-check.sh` against the merge base prints nothing. The ADR-number step of
`ci.yml` finds no number twice. `typos` 1.50.3 over `docs/adr` is clean; `typos.toml` leaves
the specs out. Every relative link of the ADR and of the lines added to the spec resolves to
a file (checked with `test -e`; lychee is not installed in this session). The design read of
the pull request (`review-before-merge`, `mode: "design"`) is recorded in the pull request.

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

### RC32

Built, by ADR-0424 section:

- §6: `SemanticsAction::is_activation` (`crates/flui-protocol/src/semantics.rs`), a match that
  names every variant under `#[deny(clippy::wildcard_enum_match_arm)]`: `Click` and
  `ShowContextMenu` are activations. `SemanticsActionInvocation::render_object`
  (`crates/flui-semantics/src/owner.rs`): the render object that formed the node, the host of a
  region node, `None` for an unbound node. `TapRegionRegistry::tell_activation`
  (`crates/flui-interaction/src/pointer/tap_region.rs`) classifies the live regions once, mints a
  contact and tells each region `Down`, `Up` and `Tap` from `TapOrigin::Semantics`, each callback
  under one `FirstPanic` it returns. The door, `PresentationState::dispatch_semantics_action`
  (`crates/flui-runtime/src/presentation/accessibility.rs`), runs the closing check, the resolve,
  the regions told for the requested action (primary for a click, secondary for a context menu),
  the closing check again (the invocation dropped under containment and
  `PresentationClosed` answered), then the handler under the same `FirstPanic`, resumed after it.
  Inside is the render ancestry in both directions: the regions on the target's ancestry, the
  target included, and a region the target is an ancestor of; the scopes on the ancestry hide
  what was drawn under them. `render_metadata` in `renderer_binding.rs` reads a box or sliver
  node's hit metadata for that walk and for `enclosing_marks`. `SemanticsActionInvocation::invoke`
  is a disallowed method in `clippy.toml`, with its one `#[expect]` in the door. The rustdoc of
  `AgentError::HandlerPanicked` names a region's callback beside the handler.
- §7: `UiRuntime::dispatch_semantics_action_for_test` (`ui_runtime/presentations.rs`, behind
  `cfg(any(test, feature = "testing"))`) answers `PresentationClosed` for an id that is not
  resident. `flui_testing::a11y::invoke_semantics_action` decodes and calls it;
  `LaidOut::invoke_semantics_action` and `Harness::invoke_semantics_action` reach it through
  their UI runtime, and `gesture_alternatives.rs` follows through them unchanged.
- Records: the section "Tap regions" of `crates/flui-interaction/docs/ARCHITECTURE.md` gains the
  activation; the sentence of `crates/flui-widgets/ARCHITECTURE.md` names the door. The
  `docs/gaps.md` bullet of §6 is removed and the bullet of §7 now lists the cases left; the §5
  bullet names `the_dismiss_node_of_a_route_dismissed_outside_pops_it_once`. Changelog fragment
  `changelog.d/render-coverage-tap-activations.md`.

Deviations:

- **No hand site of the four `flui-widgets` files moved.** Each holds a resolved invocation
  across something a single `Tester::semantics_action` call cannot place between the resolve and
  the invoke: `catalog_disclosure.rs` (an Expand and a Collapse kept across the owner's update,
  an Expand kept past an unmount), `catalog_slider.rs` (setters and increments kept across a
  narrowed range, a disablement and an unmount), `scroll.rs` (a pending reveal invoked from a
  scroll listener while another runs), `semantics.rs` (an invocation outside its UI runtime; its
  other site only resolves). Two rows of `crates/flui-objects/tests/render_object_harness.rs`
  invoke a region's click on a `RenderTester`, which has no door. Recorded in the §7 bullet of
  `docs/gaps.md`, so the block's search finds those sites as well as `flui-semantics`.
- `the_dismiss_node_of_a_route_dismissed_outside_pops_it_once` is not written: the route
  dismissed outside is RC15's unbuilt part. Recorded in the §5 bullet.
- `the_kit_door_tells_regions_as_the_runtime_door_does` compares the regions a kit tree hears
  through both doors; its closing row is not written, since no callback in a kit tree reaches a
  close carried out before the handler. `a_presentation_closed_by_a_region_callback_runs_no_handler`
  holds that check at the runtime's door. Recorded in the §7 bullet.
- The activation row of `a_press_on_an_embedded_view_is_inside_the_region_around_it` is a unit
  test of `flui-runtime` (`src/ui_runtime/tests/tap_region_activation.rs`) under the same name,
  beside the closing tests: it needs the runtime's embedding of a render object. The pointer row
  stays in `flui-interaction`.
- An action routed to another handler is classified by the action requested: an Expand that a
  node answers with its click handler tells no region.
- The rows of `platform-parity.toml` owed on devices are not added; the file is outside the
  block's Owns list.
- Workspace clippy was not run (the session's disk); a search for `resolve_semantics_action` and
  `resolve_action` finds one production caller, the door, and test roots that allow
  `disallowed_methods` (`flui-semantics`, `flui-objects`'s `render_object_harness`).

Tests written:

- `crates/flui-protocol/tests/activation_class.rs`: `every_semantics_action_has_a_tap_class`.
- `crates/flui-interaction/tests/tap_regions.rs`: the activation row of
  `two_contacts_outside_a_region_end_with_their_own_ids`.
- `crates/flui-runtime/src/ui_runtime/tests/tap_region_activation.rs`:
  `a_presentation_closed_by_a_region_callback_runs_no_handler`,
  `a_region_callback_that_closes_nothing_lets_the_handler_run`,
  `a_press_on_an_embedded_view_is_inside_the_region_around_it` (the activation row).
- `crates/flui-widgets/tests/tap_region.rs`: `a_screen_reader_activation_is_classified_by_ancestry`
  (a click and a context menu), `an_activation_of_a_merged_node_above_a_region_is_inside_it`,
  `an_activation_of_a_link_in_a_paragraph_is_inside_the_region_around_it` (a region node's host),
  `a_screen_reader_activation_is_classified_once`,
  `a_region_that_acts_on_down_closes_on_an_activation`,
  `an_activation_outside_a_consuming_region_still_runs_its_action`,
  `a_panicking_region_callback_still_runs_the_handler`,
  `an_action_that_is_no_activation_reaches_no_region_and_runs` (focus, set value, expand, scroll
  into view), `the_kit_door_tells_regions_as_the_runtime_door_does`.

Lines broken by hand, each then restored: the second closing check skipped fails
`a_presentation_closed_by_a_region_callback_runs_no_handler`; the regions not told fails the
three runtime tests and the widget tests of ancestry, merged node, once, acts on down, consuming
region and panicking callback; the descendant direction of `is_inside` dropped
fails `an_activation_of_a_merged_node_above_a_region_is_inside_it`; `is_activation` true for
every action fails `every_semantics_action_has_a_tap_class` and
`an_action_that_is_no_activation_reaches_no_region_and_runs`; the kit's door resolving and
invoking by hand fails `the_kit_door_tells_regions_as_the_runtime_door_does`; the host of a region
node left out of `render_object` fails
`an_activation_of_a_link_in_a_paragraph_is_inside_the_region_around_it`.

Checks, with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`, one crate
at a time: `cargo fmt --all` leaves no change; `cargo clippy -p <crate> --all-targets -- -D
warnings` clean for `flui-protocol`, `flui-semantics`, `flui-interaction`, `flui-runtime`,
`flui-testing` and `flui-widgets`. `cargo test` passes for `flui-protocol`, `flui-semantics`,
`flui-runtime`, `flui-testing` and `flui-widgets` (`widgets_it` 426 passed); for
`flui-interaction` every target passes but `compile_fail`, whose mismatches
(`recognizer_stays_on_its_thread`, `builder_stays_on_its_thread`,
`recognizer_set_stays_on_its_thread`, `focus_identity_cannot_be_minted`) are the diagnostics of
`std` this session cannot print without `rust-src`, as in RC15's evidence; for `flui` the lib and
`facade_it` pass with `facade_consumer` skipped, whose separate workspace build filled the disk,
and `thread_boundary_ui`, `wasm_consumer` and `perf` were not run. `tools/prose-check.sh` against
the merge base prints nothing. `tools/preflight.sh --no-mutants` at `109476ea`: no removed name
still named, no edited expectation. Typos, taplo and lychee are not installed in this session.
