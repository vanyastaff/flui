# ADR-0453: Lazy children are requested by a typed key

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-25
- **Revised:** 2026-12-28: a wheel that loops needs no signed index (§1, "More information"): it is a
  run of 2^31 slots over the index
  ([ADR-0544](ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md) §3); 2027-01-01: Confirmation names `element::lazy_children::reconcile_tests` and `element::lazy_children::tests` directly.
- **Supersedes:** [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md) §2 and §3 (the
  request and the eviction by index);
  [ADR-0052](ADR-0052-lazy-sliver-child-identity-and-recovery.md) items 1 and 2 only (the
  index-keyed map and a relocation that writes the tree slot; the reconcile stands);
  [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md) items 1 and 2 only (the
  members of `LazyMultiBoxRender` and the delegate's shape);
  [ADR-0056](ADR-0056-keep-alive-is-an-element-side-lease.md), "Releasing the last hold does not
  itself schedule anything", only (§6);
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) §1 only (the pinned set by
  index, its watch and its marks)
- **Related:** [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md) (§1's offset index
  stands; §2 and §3 state the request and the eviction by index, and "What acceptance writes, and
  what each change rewrites" names the sections this record supersedes),
  [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) §8 (the build between two layout
  passes that serves a demand, and the budget that leaves the rest to the next frame),
  [ADR-0048](ADR-0048-frame-transaction-boundary.md) (the record of a lazy delegate's panic,
  which names a position),
  [ADR-0052](ADR-0052-lazy-sliver-child-identity-and-recovery.md) (the keyed reconcile into a
  fresh map, which §5 states over a key),
  [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md) (one lifecycle for
  every lazy sliver, whose contract §3 splits),
  [ADR-0056](ADR-0056-keep-alive-is-an-element-side-lease.md) (a keep-alive lease names its
  holder, not a position; §6 closes its limit on a released hold),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (the pinned set §6 keys,
  and the watch §6 uses for every lease),
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) and
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a demand is committed
  before the builder runs, and a service keeps the first of its panics),
  [ADR-0308](ADR-0308-layout-build-fixpoint-charges-only-passes-without-progress.md) (the bound
  of the passes a demand may cost),
  [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md) (code that names no
  view type is compiled once, which §3 keeps),
  [ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md)
  (a structural edit reaches the offset index as a splice),
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (the perf scenarios that hold the costs),
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  (a kept semantics subtree records its place under its lazy host, which §4 reads as a
  `LazySlot`),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (paint leaves out what the clips hide; a kept child a pass did not lay out is left out before
  that test, by its stamp),
  [ADR-0494](ADR-0494-an-element-s-first-build-creates-its-render-object-configured-in-full.md)
  (the place of a render object is asked of the tree when it is needed and no element keeps a
  copy, which §4 builds on),
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  (§3's kind `Lazy`, its `Rows` and `Rows::keep(band, also)`, which §10 gives their demand),
  [ADR-0529](ADR-0529-a-frame-has-no-compositing-phase.md) (a frame is layout, paint and
  semantics, and the builds of a demand run between two passes of the first)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), `androidx/androidx@a6cc50a3`,
  `linebender/xilem@1b91b693` and `TanStack/virtual@24c225db` (3.21.0), each cited inline with
  its path and lines; Flutter issues
  [#141101](https://github.com/flutter/flutter/issues/141101),
  [#138977](https://github.com/flutter/flutter/issues/138977) and
  [#158982](https://github.com/flutter/flutter/issues/158982), and SwiftUI's
  [`ForEach`](https://developer.apple.com/documentation/swiftui/foreach), read on 2026-12-15,
  and Flutter's files at its tag on 2026-12-25

## Context and problem statement

A lazy render object builds only the children near the viewport. During layout it names the
children it lacks and the children it keeps, the element that hosts them builds and evicts between
two layout passes (ADR-0017 §8), and layout runs again. On `main` every name in that exchange is a
`usize`: the index of a child in a list. A viewport that scrolls a table along two axes names a
child by its row and its column, and a box has no entry to ask for a child at all. Paths below are
this repository's at `d6253c3ed`, the head of `main` on 2026-12-25.

| Fact | Evidence |
|---|---|
| A lazy sliver asks for a child by `usize` and states the band it keeps as two `usize`, through two entries the sliver layout context alone has | `crates/flui-rendering/src/context/layout.rs:516-518` (`request_child_build`), `:539-541` (`emit_retain_band`), inside the sliver-only block `:436-542` |
| A layout context is one borrow of the walk's erased answers, so each of the two entries is a dynamic call, one for every key asked. The part both protocols share is `ErasedLayoutContext<P>` | `context/layout.rs:63-71`; `crates/flui-rendering/src/protocol/sliver_protocol.rs:58`, `:231-266`; `protocol/box_protocol.rs:55`, `:162`; `protocol/erased_layout.rs:18-65` |
| The two entries feed two sinks typed by `usize`, copied from the layout walk's arena to the pipeline owner and from there to the build owner | `sliver_protocol.rs:355`, `:359`, `:486-497`; `crates/flui-rendering/src/pipeline/owner/subtree_arena.rs:314`, `:323`; `pipeline/owner/layout.rs:700`, `:707`; `pipeline/owner.rs:424`, `:435` |
| The sinks are drained by different rules: a pass that only evicts takes the bands and leaves the requests, and a request that later meets no band is served with the band `(0, usize::MAX)` | `crates/flui-view/src/owner/build_owner/child_requests.rs:150-157`, `:247-250` |
| A serviced pass allocates its transport: the two arena sinks start empty on every walk, the owner's buffers are taken whole, and the build owner groups them into two hash tables, a vector per sliver, a set of ids, a list of ids and a list of managers, with one hash per request. A pass that asks is at least ten allocations, a pass that only states its band at least six | `subtree_arena.rs:441-442`; `owner.rs:498-500`, `:511-513`; `child_requests.rs:186-196`, `:199-205`, `:211-217` |
| A service that panics has taken the requests of every sliver, so it marks each of them for layout, and the next pass asks again | `child_requests.rs:311-324`, `:340-349` |
| The host's contract with the build owner names children by index: `service(&[usize], retain_first, retain_last, …)`, `holds_resident(logical_index, child)`, `seat_resident(logical_index, child)` | `crates/flui-view/src/element/child_manager.rs:100-108`, `:121`, `:126` |
| The map from position to child is `BTreeMap<usize, ElementId>`; a reconcile fills four vectors and a fresh map | `crates/flui-view/src/element/sparse_children.rs:51-53`, `:338`, `:361`, `:389`, `:411`, `:476-480` |
| A child's index is written in four places: the map's key, the element's slot in the tree, the render child's parent data, and a table each lazy object rebuilds every pass. No element keeps a copy of it: the place of a render object is walked for when it is created (ADR-0494) | `sparse_children.rs:52`; the mount at `:675-683` and the move at `crates/flui-view/src/tree/element_tree/render_children.rs:457-466`; `crates/flui-rendering/src/parent_data/sliver_variants.rs:60-81`; `crates/flui-objects/src/sliver/logical_slot_map.rs`, rebuilt at `crates/flui-objects/src/sliver/virtualized_band.rs:796-800`; `crates/flui-view/src/tree/element_tree/render_place.rs:33-59` |
| The walk for a place hands the tree slot of a lazy host's direct child to the host element, which answers from a field of its behaviour. The manager that owns the map cannot be asked there: it is mutably borrowed while its residents mount and update, and an update asks for the place | `render_place.rs:46-48`; `crates/flui-view/src/element/sliver_adaptor.rs:955-962`, `:1239-1241`; `crates/flui-view/src/element/unified.rs:217-219`; `crates/flui-view/src/tree/element_tree.rs:347`, `crates/flui-view/src/tree/element_tree/mounting.rs:683-693` |
| A lazy child's tree slot is its index, and these readers take the position from it: the walk for a place, at a creation and at a retake; the retake and the move, which write it; the replacement of a failed resident; and the records a failure, an observer, a replay of the tree, the inspector and the testing harness keep | `render_place.rs:46-48`, read at `crates/flui-view/src/element/render_custody.rs:175-177` and `render_children.rs:204-211`; `crates/flui-view/src/tree/element_tree/global_key_retake.rs:116`, `:219`, `:323`; `render_children.rs:457-466`; `crates/flui-view/src/owner/build_owner/build_pass.rs:558-560`, `:263-271`, `sparse_children.rs:765-808`, `:1026-1042`; `crates/flui-view/src/owner/recovered_panic.rs:181-195`, `:442-452`; `mounting.rs:657-676`, `global_key_retake.rs:380-387`, `:408-414`; `ElementTree::replay_mounts`; `crates/flui-view/src/inspect.rs:119`; `crates/flui-testing/src/widgets/harness.rs:464-473` |
| The order of a host's render children, and a child's place in its semantic set, are read from one parent-data type by a downcast | `render_children.rs:56-59`, `:79`, `:229-240`; `crates/flui-rendering/src/pipeline/owner/semantics.rs:1738-1742`; `pipeline/owner/semantics/kept.rs:159`, `:209`, `:229` |
| The pinned set is built by the host as a `BTreeSet<usize>` on every service and cloned into each of six render objects | `sliver_adaptor.rs:862-893`, `:154-157`; `crates/flui-objects/src/sliver/pinned.rs:38-52` |
| One index outside the band, a list's stuck header, is a field of the render object that the host reads back into the one set it keeps outside the band | `sliver_adaptor.rs:174-176`, `:895-905`, `:741-747`; `sparse_children.rs:169-181`, `:609-641`; `crates/flui-objects/src/sliver/sliver_list.rs:137`, `sliver_varied_extent_list.rs:160`, `band_parts.rs:58` |
| A keep-alive lease names the element that holds it and no index; the host finds the child it sits in on each pass | `crates/flui-view/src/owner/keep_alive.rs:75`; `render_children.rs:102-115` |
| State follows a keyed item to a new position through a callback from a view key to an index, and the builder takes an index | `sliver_adaptor.rs:84`, `:87` |
| The render contract fixes the protocol and the parent data: `RenderSliver<Arity = Variable, ParentData = SliverMultiBoxAdaptorParentData>`; six objects implement it, and the body of `service` is compiled for each | `sliver_adaptor.rs:104-106`, `:714-830`, `:1305`, `:1645`, `:1757`, `:1857`; `sliver_tree.rs:49`; `sliver_varied_extent_list.rs:37` (both in `crates/flui-view/src/element/`) |
| The children a pass keeps are more than the children it asks for: a walk over authored extents keeps the residents of rows that take no room and asks for none of the absent ones | `virtualized_band.rs:547-580` |
| The offset index is keyed by a dense index and takes a structural edit as a splice | `crates/flui-rendering/src/virtualization.rs:309`, `:448` |
| The leases of the whole tree are resolved to children on every service, twice when a reconcile ran, into a buffer of two inline entries | `keep_alive.rs:62`, `:169-180`; `sparse_children.rs:176`, `:208`; `sliver_adaptor.rs:874` |
| A pin taken or released marks every watching host for layout, each time into a list it allocates, and a host registers its watch on every service; the release of a hold that is no pin marks nothing | `keep_alive.rs:122-141`, `:185-187`, `:195-209`, `:372-388`; `sliver_adaptor.rs:883-886`; ADR-0056, "Releasing the last hold does not itself schedule anything" |
| An object whose window has no end serves 1,000 children, a number its documentation keeps apart from the 1,000,000 above which it reads a count as "no count" | `crates/flui-objects/src/sliver/sliver_grid.rs:92-109` |
| A window with no end and a count of at most 1,000,000 is asked for whole in one pass, a request for each absent child, and one service builds every request it is handed. Nothing bounds what a pass asks for or what a service builds. The grid's documentation measures a shrink-wrapped grid of 10,001 tiles at about 0.3 s in its frame, 40,000 at 1.5 s and 160,000 at 10 s | `sliver_grid.rs:87-92`, `:474-495`, `:549-560`; `crates/flui-objects/src/sliver/sliver_fixed_extent_list.rs:318-337`; `virtualized_band.rs:88-110`; `crates/flui-view/src/element/sliver_adaptor.rs:788-825` |
| A builder that answers `None` for an index ends a list there: the host asks for no index past it and clamps the object's count, and an update of the view sets the count again. No context answers `ChildLayout::NoChild`: the walk's is `Scheduled` and the leaf's is `Unwired` | `sliver_adaptor.rs:797-799`, `:817-827`, `:921-934`, `:600-609`, `:1205-1222`; `crates/flui-rendering/src/protocol/sliver_protocol.rs:291-293`, `:486-491`; ADR-0053 item 3 |
| The frame's fixpoint serves a lazy band at most six times, and what is left is built for the next frame: past the six the frame logs a warning, evicts with no build and paints, and the service after the frame builds and marks its hosts for layout, which asks for the next frame | `crates/flui-view/src/owner/layout_builder.rs:79`, `:573`, `:639-642`, `:664-677`; `crates/flui-runtime/src/ui_runtime/frame.rs:758`; `crates/flui-view/src/owner/build_owner/child_requests.rs:359-361`; ADR-0017 §8 |
| A render object written as its configuration lays out through `&self`, and nobody has `&mut` access to it once it is mounted. Of that form `main` has the kind `Through`; the kind `Lazy` of a sliver, its `Rows` and `Rows::keep(band, also)` are accepted and not built, and no kind names children built on demand under a box | ADR-0521 §1, §3 and "Confirmation"; `crates/flui-rendering/src/layout.rs:8-11`, `layout/children.rs:13-23`; [`docs/gaps.md`](../gaps.md#accepted-adr-sections-not-built-yet) |

What other frameworks record for the same work:

| What it shows | Source | Answer here |
|---|---|---|
| Flutter keeps one map from index to element and allocates a second one, and a hash map of extents, on every rebuild; the render object keeps its own map of kept-alive children | `packages/flutter/lib/src/widgets/sliver.dart:965`, `:975-976`; `packages/flutter/lib/src/rendering/sliver_multi_box_adaptor.dart:232` | one map with one owner, rebuilt into a buffer it keeps (§3) |
| Flutter's two-axis viewport keys five maps by `ChildVicinity`, a heap object hashed on every lookup; a layout allocates two of them | `packages/flutter/lib/src/widgets/two_dimensional_viewport.dart:267-272`, `:331-334`, `:785-793`, `:1835`, `:1870` | a `Copy` key compared in a sorted buffer, no hash (§1, §3) |
| [#141101](https://github.com/flutter/flutter/issues/141101): two keyed children that trade vicinities failed an assertion, since moving one overwrote the map entry of the other | the issue, closed 2024-01-26; `two_dimensional_viewport.dart:375-388` | the reconcile fills a fresh map, so neither entry is overwritten (§5) |
| [#138977](https://github.com/flutter/flutter/issues/138977): a kept-alive cell was not removed when its hold ended, and a later query read a child without geometry; the render object's bucket and the element's map disagreed | the issue; `two_dimensional_viewport.dart:793`, `:1354-1367` | the lease lives beside the one map with no second set in the render object, and the release of a hold lays the host out, so the child leaves in the next frame (§3, §6) |
| Flutter's two-axis viewport asks its delegate again in every layout for each vicinity that has no child, a cell the delegate left empty among them: nothing remembers a `null` | `two_dimensional_viewport.dart:1481-1498`, `:338-344` | the demand remembers a key its builder declined, and the builder is not asked for it again until it is replaced (§2 item 9) |
| [#158982](https://github.com/flutter/flutter/issues/158982): keyed items of a list lose their state when their index changes unless the application supplies `findChildIndexCallback`; the two-axis delegate has no such callback | `packages/flutter/lib/src/widgets/scroll_delegate.dart:203-212`, `:528`, `:947-965` | one `find_key` for every key type (§5) |
| Compose asks for every lazy child by one `Int` and identifies its content by a boxed `Any` key, hashed; a pinned item holds its key and a last known index | `compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/lazy/layout/LazyLayoutMeasureScope.kt:50`, `:67`; `LazyLayoutItemProvider.kt:77-109`; `LazyLayoutKeyIndexMap.kt:52-95`; `LazyLayoutPinnableItem.kt:90-99` | options 3 and 6 |
| Masonry's virtual scroll states one contiguous range of `usize` and holds a `BTreeMap<usize, _>` of children; one axis, no item identity | `masonry/src/widgets/virtual_scroll.rs:196`, `:208`, `:422`, `:449` | option 13 |
| TanStack Virtual keys its measurement cache by an item key, one hash lookup per row | `packages/virtual-core/src/index.ts:405`, `:540`, `:715` | the rejected form of §7 |
| SwiftUI gives the application item identity alone (`Identifiable`, or an `id` argument) and no position | `ForEach` | option 6 |

The question: by what does a lazy render object name the child it asks for and the children it
keeps, so that a list keeps its index at no cost, a two-axis viewport names a cell, and each
piece of state in the exchange has one owner?

## Decision drivers

- **A list pays nothing for the second key type.** The index form compiles to what `main` has or
  to less: no boxed key, no hash of a key, no dynamic call for a key.
- **One owner for each piece of state.** `main` writes a child's index in four places and drains
  two halves of one statement by different rules ("Recurring defects": a copy of state that
  misses its source, state spread over several records whose rules disagree).
- **No context type and no pipeline buffer carries a key type.** A type parameter there reaches
  every render object's layout entry and every erased context, for one feature of two families.
- **A key's order and equality are framework code.** The request path sorts and searches keys
  while a host is borrowed; user code there would need an unwinding and re-entrancy answer at
  every comparison.
- **State follows the item, not the position.** An insertion above a row moves its position.
  Its state, its keep-alive hold and its pin stay with it.
- **Every queue is bounded by something the frame controls,** a service that cannot build the
  whole of a demand says so in its typed answer, and a set the application controls is named as
  one.
- **A bound on builds cuts no layout.** A frame builds a bounded number of children, and every
  child that is built is laid out by every pass whose window holds it: a bound that stops a
  layout walk leaves a painted child blank.
- **A builder is asked once for a key it leaves empty,** until the builder or a count changes.
  A key that has no child is no reason for another pass, and none for another frame.
- **No request is dropped.** A key a pass states is delivered to its host or stays where it was
  stated, on every exit: a host that is missing, a service that panics part of the way
  ("Before each push", item 3).
- **A settled pass allocates nothing.** The request path is on the frame path of every scroll.
- **Code is not compiled once per render type where it names none** (ADR-0405's argument, applied
  to the lazy objects).
- **The offset index stays a leaf** (ADR-0003 §1): `flui_rendering::virtualization` names no
  child, no element and no key.
- **The decision holds in both forms of a render object.** The lazy slivers are `RenderSliver`
  on `main`, and ADR-0521 §8 moves their family last. What is decided here is who owns each
  piece of state, so that the move changes the entry a body calls and nothing else.
- **No element keeps a copy of its place** (ADR-0494): the position of a lazy child is asked for
  where it is needed.

## Considered options

For the name of a lazy child:

1. A typed position key: an associated type of the render contract, `usize` for a list and
   `CellIndex` for a table.
2. A second request seam for boxes, beside the sliver one, with its own element and map.
3. One `usize` for every lazy object: a table maps a cell onto `row * columns + column`.
4. No two-axis key: a lazy column of lazy rows.
5. An erased key: a boxed or hashed value the pipeline carries without knowing its type.
6. The item's identity as the name: the layout asks for an item key and positions are derived.
7. A type parameter on the layout context and the pipeline's sinks.
8. An ordinal the render object mints: the object keeps a table from a cell to a dense `usize`,
   and the sinks, the host's map and the slot stay `usize`.

For the transport of a demand:

9. The render object owns its demand, and the pipeline carries only which hosts stated one.
10. The pipeline's sinks carry the key behind `dyn Any`.
11. The pipeline's sinks carry a key encoded into a fixed number of words.

For the shape of a demand:

12. A region to keep and, apart from it, the keys wanted.
13. The region alone: every key in it that is absent is wanted.

For the host's map:

14. A sorted buffer searched by comparison.
15. A `BTreeMap`.
16. A hash map.

For who may be a key:

17. A sealed trait.
18. An open trait an application or a package implements.

For the position a host hands down to a child's render object:

19. One enum of the positions.
20. Two erased words and a function that writes them.

For the tree slot of a lazy child:

21. It names nothing, and every reader takes the position from the host.
22. It stays the position, a mirror the host writes.

For how the position reaches a render object created under a lazy child:

23. The host answers by child from its map where no service of it runs, and hands the value
    down inside one.
24. A copy on the child element and on each element under it, down to the first render
    element.
25. A copy of the mapping in the host's behaviour, asked by tree slot, as on `main`.

For the bound on what a frame builds:

26. The host builds at most a stated number of children in one service, and a pass names every
    key its window lacks.
27. A pass wants at most a stated number of keys, and answers `ChildLayout::Deferred` past it.
28. No bound: a service builds every key it is handed, as on `main`.

For a key the builder declines:

29. The object remembers it in a record its layout reads: a list in its count, any other object
    in its demand.
30. The host remembers it, beside its map.
31. Nobody does: the builder is asked again by every pass.

## Decision

Chosen options: 1, with 9, 12, 14, 17, 19, 21, 23, 26 and 29. A lazy render object names a child
by a **position key**, an associated type of its render contract: `usize` for a list, `CellIndex`
for a two-axis viewport. The render object's node owns its **demand**, the region it keeps and the
keys it wants, committed as one value; the pipeline carries only which hosts stated one. The host
element owns the one map from key to child, and no element holds a copy of a position. A pass
names every key its window lacks, the host builds at most 1,000 children in one service, and the
builder is not asked twice for a key it declined. An item's identity stays the view key
(ADR-0052), and it is what moves state when a position changes.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A list's key | `usize` by value: no boxed key and no hash of a key. No dynamic call for a key: `want` and `take` make none, and a pass makes two, one when it opens (`demand_pass`) and one when it commits (`retain`), where `main` makes one for every key asked. The builder stays one `Rc<dyn Fn>` call per built child, as on `main` | the bounds of `LazyKey` (§1) and the signatures of §2, by the compiler; `a_demand_pass_records_keys_without_the_heap` |
| A layout pass of a lazy host that changes no child, and its service | 0 allocations and 0 reallocations in the request path (the pass, its commit, the set of hosts, the service), with three leases held in the tree and one pinned child among its cases, which spill the two inline entries `main` resolves them into, and with a demand that holds declined keys | `a_settled_lazy_pass_allocates_nothing`, and the perf scenario `lazy_list_settled_pass` of flui-view under `flui_testing::perf::Baselines` |
| A warm scroll of one screen of a 10,000-row list | at most 530 allocations and at most 34 reallocations. `main` holds 546 and 34, and its measured frame serves at least two passes: one that asks, at least ten transport allocations, and one that only states its band, at least six (the context table). Neither is left | `perf_a_warm_scroll_reuses_what_the_earlier_ones_kept`, whose baseline is `crates/flui-widgets/perf/baseline/list_10k_scroll_warm.toml` |
| What one service may build, and one frame for a host | at most `MAX_BUILT_PER_SERVICE`, 1,000 children, in one service, whatever number of keys the builder declines in it; at most 6,000 in a frame's layout, which is that times the six band passes of ADR-0308, and 1,000 more by the service that follows the frame. By the measurement `sliver_grid.rs:87-89` records, about 30 µs a tile, a service is about 30 ms of builds and the builds between two paints about 0.2 s, where `main` builds 160,000 tiles in one frame of 10 s. A pass names every key its window lacks and lays out every resident of it, so no child that is built is left out of a frame | `a_service_builds_at_most_its_cap_and_gives_the_rest_back`, `a_window_past_the_cap_fills_with_every_resident_laid_out`, which counts the builds of each service and reads each frame's draw list |
| A key the builder declines | the builder is called once for it while the key stays in the window and the builder is the one that declined it. A window of 1,600 keys whose first 1,200 are declined is full after one service. A window whose every key is declined costs one service that answers `Worked`, one pass that wants nothing and one service that answers `Settled`, and no pass and no frame after that | `a_window_whose_first_thousand_keys_are_declined_fills_behind_them`, `a_host_whose_keys_are_all_declined_comes_to_rest`, `a_replaced_builder_is_asked_again_for_the_keys_it_declined` |
| What a demand may hold | at most `MAX_ABSENT_KEYS`, 1,000,000 keys, in each of its three buffers (the pass under way, the committed keys, the declined keys): 8 MB of `usize` or 16 MB of `CellIndex` each at the bound, which is the largest window an object of `main` asks for whole (`sliver_grid.rs:92`). A window that lacks 5,000 children holds 10,000 keys, 80 KB of `usize`. Past the bound no walk is cut: the key is not recorded, and a later pass names it | `a_pass_names_every_key_its_window_lacks`, `a_pass_past_the_bound_records_no_more_and_answers_as_before`, `the_declined_keys_stop_at_the_bound` |
| A key looked up in the host's map | a binary search of a sorted buffer; 0 hashes | `LazyKey` has no `Hash` bound and neither `CellIndex` nor `LazySlot` derives `Hash`, so code generic over a `LazyKey`, and code that names a cell or a slot, cannot key a hash table by a position. Code that names `usize` can, and `LazyChildren<K>` holds no table |
| Host code per key type | the reconcile, the eviction and the build loop are compiled once per key type, where `main` compiles `service` once per render type, six times | no gate: the `size` job measures a counter that links no lazy host. The change that builds §3 reports the symbol sizes `nm -S -C` prints for a binary that links the lazy lists |
| The slot a host hands down, and that a kept semantics record and a recovered panic hold | `size_of::<Option<LazySlot>>() == 3 * size_of::<usize>()`, the size of the `Option<SliverSlot>` a place carries on `main` (`render_place.rs:22`) | a `const` assertion beside `LazySlot` |
| A hold released on a child outside the region | the child leaves in the frame the release schedules, with no scroll and no other mark. Any number of releases between two services cost one copy of the watching hosts' handles, into a buffer the table keeps, and one layout of each lazy host mounted in the tree | `releasing_the_last_hold_lays_its_host_out_and_the_child_leaves`, `many_releases_between_two_services_mark_each_host_once`, `harness_two_axis_viewport_removes_a_released_keep_alive_child` |
| A two-axis viewport over 20,000 by 200 cells with a pinned row and column, scrolled to its end | the keys wanted, the children built, the children laid out and the heap counts equal those of 2,000 by 20 cells in the same viewport | `harness_two_axis_viewport_cost_does_not_grow_with_its_extent`, which counts keys wanted and children laid out in the harness of flui-objects, and the perf scenarios `two_axis_scroll_to_end_small` and `two_axis_scroll_to_end_large` of flui-widgets under `Baselines::hold_scaling` |
| What an application writes | a list's builder stays `Fn(usize) -> Option<BoxedView>` and its `find_index_by_key` keeps its name; a two-axis builder takes a `CellIndex` | the lazy-list widget suites, unchanged; the two-axis widget tests |

### §1 A lazy child is named by a `LazyKey`

```rust
// crates/flui-rendering/src/lazy.rs

/// The position of a lazy child among its siblings: where it sits, not which item it shows.
pub trait LazyKey: Copy + Ord + fmt::Debug + sealed::Sealed + 'static {
    /// The set of keys a layout pass keeps built.
    type Region: KeyRegion<Self>;
    /// The key `slot` holds, or `None` when it holds a key of another type (§4).
    fn of_slot(slot: LazySlot) -> Option<Self>;
}

/// A set of keys, answered without a walk. `Default` is the set that holds none.
pub trait KeyRegion<K>: Copy + Default + PartialEq + fmt::Debug {
    fn contains(&self, key: K) -> bool;
    /// Whether the viewport shows `key`, and does not hold it only for its cache extent. A
    /// region that was told no shown part shows every key it contains.
    fn shows(&self, key: K) -> bool;
    /// Whether the region keeps a key for the child that stands at it: a service that brought new
    /// data evicts nothing by it (§6). `false` for a region that holds places alone.
    fn follows_a_child(&self) -> bool { false }
}

impl LazyKey for usize     { type Region = IndexBand; }
impl LazyKey for CellIndex { type Region = CellRegion; }

/// A half-open run of indices, the part of it the viewport shows, and one index kept outside
/// it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexBand { first: usize, end: usize, shown: (usize, usize), kept: Option<usize> }

impl IndexBand {
    pub fn new(indices: Range<usize>) -> Self;
    /// The same band, of which the viewport shows `indices`.
    pub fn showing(self, indices: Range<usize>) -> Self;
    /// The same band, which also keeps `index` and shows it, wherever it lies: a stuck header.
    pub fn keeping(self, index: Option<usize>) -> Self;
}

/// The row and the column of a cell of a two-axis viewport, ordered by row and then by column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellIndex { pub row: usize, pub column: usize }

/// Every cell whose row is in `rows` and whose column is in `columns`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellRegion { rows: AxisRuns, columns: AxisRuns }

/// Up to three half-open runs along one axis: a leading pinned run, the body, a trailing
/// pinned run; and the part of the body the viewport shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AxisRuns { /* private */ }
```

Each bound is a rule of the request path:

- **`Copy`.** A key is stored, moved and dropped by value. No `Clone` and no `Drop` of a key
  runs, so no code of an application runs when a buffer of keys is sorted, swapped or cleared.
- **`Ord`, and no `Hash`.** The order is the storage order of the host's map (§3), the order
  the builder is called in among the keys a service builds together (§3) and the order of the
  render children. Generic code over a `LazyKey`
  cannot key a hash table by it, and `CellIndex` derives no `Hash`, so code that names that type
  cannot either. Code that names `usize` can, and the host's map is generic over the key.
- **Sealed.** The implementations are `usize` and `CellIndex`, both in `flui-rendering`, so every
  `cmp` and every `Debug` the host runs while it is borrowed is framework code. A third key type
  is added by the record that needs it; removing the seal later breaks no caller.
- **`Region` is `Copy` and answers `contains` and `shows` in constant time.** Nothing iterates
  a region: a band over ten million rows that take no room costs six words, and the work of a
  pass is bounded by the children that exist and the keys it wants.
- **A region says which of its keys the viewport shows.** A window is the viewport and its
  cache extent, and a service that cannot build all of it builds the shown keys first (§3).
  Each of the six objects states the run from the constraints' `scroll_offset` and
  `remaining_paint_extent`, as it states the band from `cache_origin` and
  `remaining_cache_extent` (`crates/flui-rendering/src/constraints/sliver_constraints.rs:57`,
  `:66`, `:79`, `:82`). A pinned row or column of a table is shown, and so is a kept index. An
  object that states no shown part has its keys built in ascending order.

**The name.** A two-axis child is named by its `CellIndex`, in the words the field has for a
table: a cell, its row and its column (WAI-ARIA's `gridcell`, `aria-rowindex` and
`aria-colindex`; CSS Grid's `grid-row` and `grid-column`). Flutter's `ChildVicinity` names the same
value by a word nothing else uses. The type is not `Cell`, which `core::cell::Cell` already is in
every file of the crate that would import it, and it is an index, not the cell: a list child is
named by an index, a table child by a `CellIndex`.

**The order.** `CellIndex` is `{ row, column }` and orders by row first, where Flutter's vicinity
is `(x, y)`, the column first. The cells of one row are then adjacent in the host's map, so a row
that scrolls out is one contiguous run of it; the default order of the render children is reading
order; and the fields read in the order ARIA, CSS and a matrix index give them. Paint and hit
order among pinned and body cells are the viewport's own, not this order.

`CellRegion` is a product of runs, not a list of rectangles. The cells a table keeps are
the body, the pinned rows across the visible columns, the pinned columns across the visible
rows and the corners where the two meet: nine rectangles, which are the product of three runs
of rows and three of columns. The product is twelve words, and sixteen with the shown part of
each body. It tests a cell with at most twelve comparisons (two for each of three runs on each
of two axes), for `contains` and for `shows` alike, and cannot state a set no table keeps. Its
fields are private, so it can gain a form the first object that needs one brings.

### §2 The render object's node owns its demand, and commits it as one value

```rust
// crates/flui-rendering/src/lazy.rs

/// What a lazy object asks of its host: the region it keeps and the absent keys it wants.
pub struct LazyDemand<K: LazyKey> { /* the committed region and keys, the buffer of the pass
                                       under way, the declined keys; private */ }

impl<K: LazyKey> LazyDemand<K> {
    pub const fn new() -> Self;
    /// The region of the last committed pass; `None` before the first.
    pub fn region(&self) -> Option<K::Region>;
    /// Moves the wanted keys of a commit the host has not taken into `wanted`, ascending, and
    /// returns its region; `None` when no pass committed since the last call.
    pub fn take(&mut self, wanted: &mut Vec<K>) -> Option<K::Region>;
    /// Gives back the keys of the last `take` that a service did not build, ascending, so that
    /// the next `take` answers its region again with them, even when there are none. A pass
    /// committed since that `take` stands, and `unbuilt` is cleared either way.
    pub fn restore(&mut self, unbuilt: &mut Vec<K>);
    /// Records `keys`, ascending, as keys the builder answered `None` for, and says whether it
    /// recorded one it did not hold. A key the committed region does not hold is left out, and
    /// so is one past `MAX_ABSENT_KEYS`.
    pub fn decline(&mut self, keys: &[K]) -> bool;
    /// Forgets every declined key, and says whether it held one.
    pub fn forget_declined(&mut self) -> bool;
}

/// One layout pass's statement. Dropped without `retain`, it changes nothing.
pub struct DemandPass<'d, K: LazyKey> { /* private */ }

impl<K: LazyKey> DemandPass<'_, K> {
    /// Names `key`, whose child is absent. `NoChild` when the demand holds the key as
    /// declined; `Scheduled` otherwise, with the key recorded as wanted; `Unwired` when no
    /// pipeline lays the node out.
    pub fn want(&mut self, key: K) -> ChildLayout;
}

// On `LayoutContext<'_, P, A, PD>`, in the block both protocols share (`context/layout.rs:84`):
pub fn demand_pass<'d, K: LazyKey>(&mut self, demand: &'d mut LazyDemand<K>) -> DemandPass<'d, K>;
pub fn retain<K: LazyKey>(&mut self, pass: DemandPass<'_, K>, region: K::Region);

// On `ErasedLayoutContext<P>` (`protocol/erased_layout.rs:18`), which names no key:
/// Whether the node is laid out by a pipeline, which a host may serve.
fn serves_lazy_children(&self) -> bool;
/// Records the node among the hosts with a committed demand.
fn note_lazy_demand(&mut self);

/// The children one service of a host builds.
pub const MAX_BUILT_PER_SERVICE: usize = 1_000;

/// The absent keys a demand holds in each of its buffers: the keys a pass wants, and the keys
/// the builder declined.
pub const MAX_ABSENT_KEYS: usize = 1_000_000;
```

`LazyDemand<K>` is a field of a render object of the form the lazy slivers have on `main`
(`RenderSliver`), and of the node of one written as its configuration (§10). `request_child_build`,
`emit_retain_band`, the two sinks behind them, and `PipelineOwner::take_pending_child_requests`
and `take_pending_retain_bands` are removed.

1. **One statement.** The wanted keys reach the host only through `retain`, which takes the pass
   by value and the region with it. `retain` drops the wanted keys the region does not hold,
   sorts the rest ascending without duplicates, and replaces the committed region and keys
   together. A wanted key without a region, and a region from one pass beside keys from
   another, cannot be written. The band `(0, usize::MAX)` of `main` has no counterpart.
2. **A pass that does not finish states nothing.** A `DemandPass` dropped without `retain`, by
   an early return or by a child's layout that unwinds, leaves the last committed demand as it
   was. The pass's buffer is cleared when the next pass opens.
3. **The later statement wins.** A demand is the whole of what the object asks, not a change to
   it. Two layout passes before one service leave the second pass's demand.
4. **A pass makes two dynamic calls, and a key none.** A layout context is one borrow of the
   walk's erased answers (`context/layout.rs:63-71`). `demand_pass` asks them once whether a
   pipeline lays the node out, and `retain` tells them once that the node committed. Both
   entries are on `ErasedLayoutContext<P>`, the part the box and the sliver protocol share, so a
   box states a demand through the same two. `want` reads the declined keys of its demand and
   pushes into a buffer the pass borrows, and `take` is a swap: neither reaches a context.
5. **The pipeline carries a set of hosts.** `note_lazy_demand` records the node's `RenderId` in
   `PipelineOwner::pending_lazy_hosts`, a `flui_foundation::SlotSet<RenderId>` the owner keeps
   and lends to the walk as it lends the list of laid-out boundaries (`subtree_arena.rs:44-61`,
   `:443`; `pipeline/owner/layout.rs:673`, `:780`).
   - Every committed pass records its host, a pass whose region equals the last one included: a
     lease released since then changes what the same region evicts (§6), and a host whose view
     was replaced is owed a reconcile in the same frame (`sliver_adaptor.rs:685-696`).
   - An id is in the set once, however many passes commit before a service.
   - An id leaves the set when a building service of its host returned with no key left
     unbuilt (item 8), or when its render node is removed from the tree. The set is so bounded
     by the lazy render objects alive, with or without a build owner that serves it.
   - A walk that unwinds returns the set as a finished walk does: the walk's panic is caught and
     what it recorded is committed before the panic goes on (`pipeline/owner/layout.rs:656-663`,
     `:690-707`), so an object that committed before the panic keeps its host recorded.
6. **A context with no pipeline behind it says so, and a box without children is still asked.**
   Two contexts answer a layout: the driver's, in the walk, and `LeafLayoutContext`
   (`protocol/erased_layout.rs:71-160`), which answers a node without children.
   - The sliver walk always takes the driver's, since a lazy sliver starts with no child
     (`subtree_arena.rs:1613-1619`). The box walk hands a childless box the leaf context
     (`:1183-1196`, `crates/flui-rendering/src/storage/entry.rs:469-503`), and a two-axis
     viewport starts as one.
   - So the leaf context has the two entries as the driver's have them. Built by the walk, it is
     given the set and the node's id: it answers `true` and records. Built with neither, by
     `RenderEntry::layout_leaf_only` outside a walk (`entry.rs:446-465`), it answers `false`,
     and the pass it opens answers `ChildLayout::Unwired` to every `want` and commits nothing,
     as that context answers a request on `main` (`sliver_protocol.rs:290-293`).
7. **A pass names every key its window lacks, and no bound stops its walk.** `want` answers
   `Scheduled` for an absent key the builder has not declined, as `request_child_build` does on
   `main` (`sliver_protocol.rs:486-491`), so a walk goes on over its whole window and lays out
   every resident of it. The bound on builds is the host's (§3), and a pass is not told of it.
   - **What a demand holds.** A pass records at most `MAX_ABSENT_KEYS` keys, 1,000,000. Past
     that, `want` still answers `Scheduled` and records nothing: the key is owed, and a later
     pass names it once keys before it are built or declined. The number is
     `MAX_UNBOUNDED_WINDOW_CHILDREN` of flui-objects (`sliver_grid.rs:92`), the largest count a
     window with no end is asked for whole on `main` and, by that file's measurements
     (`:87-91`), above every count that renders. One line there holds the order of the two,
     `const _: () = assert!(MAX_UNBOUNDED_WINDOW_CHILDREN <= MAX_ABSENT_KEYS);`, so every
     window `main` asks for whole is named whole.
   - **`main` has no such bound.** A fixed-extent list of ten million rows, each a
     ten-thousandth of a pixel, pushes ten million requests in one pass
     (`sliver_fixed_extent_list.rs:313-317`, `:491-511`). The extent and the count are an
     application's, and so is a lazy object a package writes (`LazyRender`, §3), so the demand
     is a queue filled by code this crate does not own.
   - **What a key costs.** 8 bytes of `usize` or 16 of `CellIndex`, beside a child of several
     hundred bytes that it asks for. The demand's buffers keep the capacity of the largest
     pass for the life of the object ("Consequences").
   - **The window an object serves stays the object's.** `UNBOUNDED_SENTINEL_WINDOW`, the
     grid's window for a count that means "none", stays in flui-objects with its own value,
     1,000 (`sliver_grid.rs:109`), and so does `AUTHORED_BAND_LIMIT`, the keys one walk of an
     authored band asks for the first time (`virtualized_band.rs:309-319`). A second line in
     `sliver_grid.rs` holds `UNBOUNDED_SENTINEL_WINDOW <= MAX_BUILT_PER_SERVICE`, so a window
     with no end is built by one service, as on `main`.
   - **What a frame builds.** A frame is layout, paint and semantics (ADR-0529), and its layout
     serves a band at most `MAX_LAZY_BAND_PASSES` times, six (ADR-0308 §1,
     `crates/flui-view/src/owner/layout_builder.rs:79`, `:639-642`), so a host builds at most
     6,000 children in a frame. Past the six the frame evicts with no build and paints
     (`:664-677`), and the service that follows it
     (`crates/flui-runtime/src/ui_runtime/frame.rs:758`) builds 1,000 more and marks the host
     for layout, which asks for the next frame, as ADR-0017 §8 leaves what its budget did not
     reach: at most 7,000 builds between two paints. Each of those frames paints every child
     built before its last pass.
   - **What ends it.** Every service that leaves a key unbuilt has built 1,000 children (§3),
     and the keys a window lacks are at most its size, so a window of `n` buildable keys is
     full after `n / 1,000` services, rounded up. A window that lacks at most 1,000 children is
     built by one service, as on `main`.
   - `ChildLayout` keeps the three answers it has on `main` (`sliver_protocol.rs:176-185`), and
     no match on it in flui-objects changes. The table below says what each does while keys
     are owed.
8. **A demand leaves its node only by `take`, and a host leaves the set only when a building
   service of it returned with no key left unbuilt.** A service runs with the pipeline cell
   closed (`layout_builder.rs:639-640`, `frame.rs:758`). It lends the object to itself with
   `PipelineCell::update_render_object::<R>`
   (`crates/flui-rendering/src/pipeline/owner/cell.rs:287`), `take`s the demand into a buffer it
   keeps, and releases the object before the builder runs (ADR-0287). The id is removed from the
   set after `service` returned. The other outcomes:
   - **The service stopped at its cap.** It gives the keys it did not build back with `restore`
     and its id stays in the set (§3). It answered `Worked`, so the host is laid out again, and
     that pass's demand is the later statement (item 3).
   - **The checkout answers `None`.** Of its three causes (`cell.rs:284-286`), a stale id is
     not served: the service asks the set again before each host, and the removal of a node
     takes its id out. Another type under the id, and an object already checked out up the
     stack, are each a `BUG:`. A manager is registered under the id of the render object its
     own element created, and no service runs inside an update of the object it serves: the
     closure of an update holds neither the build owner nor the element tree a service needs.
     No answer of the service says "busy", so no pass is charged and no frame is owed for a
     demand nobody read.
   - **`take` answers `None` in a building service.** No pass committed since the last `take`,
     which a host in the set contradicts unless another caller took the demand through the
     object (§3). The service answers `Served::Settled` and the id leaves the set: the keys
     that caller took are its to build, and the next pass of the object asks for what is
     still absent.
   - **No manager is registered for the id.** The id stays in the set while its node lives, and
     no frame is owed, since nothing could serve one. A manager registers in its host's first
     build, right after the render object is created (ADR-0494) and before that object's first
     layout, so the service that follows finds the entry.
   - **A service that only evicts** reads `region()`, takes nothing and leaves the id, so the
     building service that follows finds the keys. On `main` that rule is two drains that differ
     (`child_requests.rs:150-157`).
   - **The service panics.** §9 says what each of the three records holds then: the map, the
     demand and the set.

   No exit drops a request: a key is in the demand, or its child is in the map, or the builder
   declined it, or declined a key before it in a source that ends at its first declined key
   (item 9), or the source no longer holds it when the service begins (§3 step 1), and the update
   that changed the count asks for the layout that states the window again; and the node's id is in
   the set while a key is in the demand.
9. **A key the builder declined is remembered by the object, in the record its layout reads.**
   A host that hears `None` for a key hands the key to the object (`LazyRender::decline`, §3),
   and the object keeps it in one of two records, by what an empty key means to it:
   - **A list ends at it.** Each of the six objects clamps its count to the key, as the host
     does for it on `main` (ADR-0053 item 3; `sliver_adaptor.rs:817-827`, `:921-934`). The key
     is then outside the object's window, so no pass names it, and the demand holds nothing
     for it. The update of the view that sets the count again is what asks again, as on `main`
     (`:600-609`, `:1205-1222`).
   - **Any other object keeps the key in its demand** (`LazyDemand::decline`), ascending. `want`
     answers `ChildLayout::NoChild` for it and records nothing, so the key is neither owed nor
     sent to the host, and its builder is not called again. A walk that asks in ascending
     order is answered from a cursor into the declined keys, in constant time for each key,
     and any other order by a binary search. A demand that holds none answers with one
     comparison.
   - **Until when.** `retain` drops the declined keys its region does not hold, in one pass
     over them, and does not walk them when the region equals the one last committed. So a
     key that scrolls out is forgotten, and asked again when it scrolls back, as a child that
     scrolls out is built again. The host forgets all of them (`LazyRender::forget_declined`)
     in the update that replaces its builder, its key lookup or a count, before the layout
     that update schedules (`sliver_adaptor.rs:188-196`, `:1182-1187`, `:1003-1007`). A
     reassemble reaches the host as that update: it marks every element for a build
     (`crates/flui-view/src/owner/mark_every_element.rs:34-62`, `:112-123`), and a builder
     delegate never compares equal to the one before it. A delegate that does compare equal
     keeps its declined keys as it keeps its residents.
   - **What a decline means for progress.** A key newly declined changes what `want` answers
     for it, so `decline` answers a layout impact and the service answers `Worked` (§3). A key
     the demand already held, or could not hold, changes nothing and is no work. Declined keys
     take no part in the cap of a service: a window whose first 1,200 keys are declined and
     whose next 400 are not is built by one service, which calls the builder 1,600 times and
     builds 400 children.
   - **Its bound.** The demand holds at most `MAX_ABSENT_KEYS` declined keys. A key past that
     is not remembered: each pass that walks it wants it again and each service hears `None`
     for it again, which is no work, so the host comes to rest. A window of more than a
     million empty keys is what this cuts: a key behind a million remembered empty ones and a
     million more in the walk's order is never recorded, and the window stays short of it,
     the same in every frame, as the window for a count that means "none" does on `main`
     (`sliver_grid.rs:94-108`).

The two entries of the layout context are generic methods that take the demand as an argument, so
no context type gains a parameter, and the erased contexts and the pipeline name no key. An object
that holds a `LazyDemand<usize>` cannot commit a `CellRegion`: the two meet in `retain`'s
signature.

What each match on `ChildLayout` does while keys are owed. None changes: `Scheduled` means on
`main` that the child comes in a later pass of the frame, and here that it comes in a later
pass, of this frame or the next.

| Site on `main` | What it does with `Scheduled` | While a service has left keys unbuilt |
|---|---|---|
| The band walk, `virtualized_band.rs:854-872` | goes on with the virtualizer's estimate for the row | the same in every pass until the row is built. The scroll extent holds the estimate for the row, and the estimate follows the mean of the rows the band has measured (`:876-900`), so it moves as each service's rows are measured, through the correction that keeps the anchor still (ADR-0051) |
| The walk over a span, `virtualized_band.rs:977-985` | the wildcard arm: goes on | the same |
| `sliver_fixed_extent_list.rs:499-511`, `carousel/render.rs:394-401` | the wildcard arm: goes on over the window. The extent is the count times the item's extent, with no estimate | the same: the scroll extent does not move while the window fills |
| `sliver_grid.rs:556-559` | folds `matches!(.., Scheduled)` into `requested` and goes on over the window; the extent is the delegate's | the same, so `placement.place(.., !requested)` at `:635-637` is not told the roster is settled until no key is owed |
| `sliver_list.rs:395-396`, `sliver_varied_extent_list.rs:392-393` | fold `matches!(outcome, Scheduled)` into `requested`, which decides `settled` at `:415` and `:416` | the same: not settled until no key is owed |
| The stuck header, `band_parts.rs:118` | discards the answer | the same |

`NoChild` reaches none of these sites from the six objects: each ends at its first declined key
(item 9), so its window holds no declined key and its `NoChild` arms stay as unreached as they
are on `main`, where no context answers it. An object that keeps declined keys in its demand
reads `NoChild` as a key with no child: it lays out nothing for it and owes nothing. `Unwired`
stops a walk as it does on `main`.

Every resident of a window is laid out by every pass, so paint, hit test and semantics, which
read the stamp a parent's layout gives the children it placed
(`crates/flui-rendering/src/pipeline/owner/paint/node.rs:372-383`, ADR-0056), leave out no child
that is built and in the window. A child that is not built yet has nothing to show, in a frame
that ends before its service as in the pass of `main` that asks for it.

### §3 The host owns the one map from key to child

```rust
// crates/flui-view/src/element/lazy_children.rs, which replaces sparse_children.rs

pub(crate) struct LazyChildren<K: LazyKey> {
    /// Ascending by key, one entry for a key and one for a child.
    residents: Vec<Resident<K>>,
    /// The buffer a reconcile or a building service fills and swaps with `residents`.
    spare: Vec<Resident<K>>,
    /// The keys taken from the demand.
    wanted: Vec<K>,
    /// The keys the builder answered `None` for in this service, ascending.
    declined: Vec<K>,
    /// The keys this service took and did not build, ascending: given back to the demand.
    unbuilt: Vec<K>,
    /* the held and the pinned children resolved for this service, the reconcile's working
       buffers: kept between services */
}

struct Resident<K> { key: K, child: ElementId }

// crates/flui-view/src/element/lazy_render.rs

/// What a host needs of a render object whose children it builds on demand.
pub trait LazyRender: 'static {
    type Key: LazyKey;
    /// Whether the keys after a declined one have no child either. A list's source ends at its
    /// first `None` (ADR-0053 item 3); an empty cell of a table says nothing of the next.
    const ENDS_AT_DECLINE: bool;
    /// The region of the last committed pass: what a service that only evicts reads.
    fn region(&self) -> Option<<Self::Key as LazyKey>::Region>;
    /// `LazyDemand::take` of the object's demand.
    fn take_demand(&mut self, wanted: &mut Vec<Self::Key>)
        -> Option<<Self::Key as LazyKey>::Region>;
    /// `LazyDemand::restore`, with the keys a service took and did not build.
    fn restore_demand(&mut self, unbuilt: &mut Vec<Self::Key>);
    /// The builder answered `None` for `keys`, ascending. The object records them where its
    /// layout reads them (§2 item 9); the impact is none when it held them all.
    fn decline(&mut self, keys: &[Self::Key]) -> RenderUpdateImpact;
    /// The builder, the key lookup or a count was replaced: `LazyDemand::forget_declined`.
    fn forget_declined(&mut self) -> RenderUpdateImpact;
    /// The keys a pin holds outside the region, ascending (§6).
    fn set_pinned(&mut self, keys: &[Self::Key]) -> RenderUpdateImpact;
}

pub trait LazyMultiBoxRender:
    LazyRender<Key = usize>
    + RenderSliver<Arity = Variable, ParentData = SliverMultiBoxAdaptorParentData>
{
    /* unchanged from `main` (`sliver_adaptor.rs:104-177`): `Config`, `KIND`, `create`, `update`,
       `item_count`, `set_item_count`, `set_semantic_set`, `set_collection_label` and
       `set_placement`. Removed: `set_pinned_indices` and `kept_outside_band` */
}

// crates/flui-view/src/element/child_manager.rs

pub(crate) trait ChildManager {
    fn service(&mut self, pass: ServicePass, tree: …, owner: …, pipeline: …) -> Served;
    /// After a service that panicked: gives the keys it took and did not build back to the
    /// demand, and hands the object the keys it had declined (§9).
    fn restore_unserved(&mut self, pipeline: &PipelineCell);
    fn host(&self) -> Option<ElementId>;
    fn forget_child(&mut self, child: ElementId);
    /// The position of the resident `child`, or `None` when it is no resident.
    fn resident_slot(&self, child: ElementId) -> Option<LazySlot>;
    /// Records `child` at `slot`, which `forget_child` left vacant.
    fn seat_resident(&mut self, slot: LazySlot, child: ElementId);
    /// The residents, ascending by key.
    fn extend_children(&self, out: &mut Vec<ElementId>);
    fn retire_children(&mut self);
}

pub(crate) enum ServicePass { Build, EvictOnly }

pub(crate) enum Served {
    /// A child was built, evicted or moved, the object recorded a key as declined, or the
    /// pinned keys changed: the host lays out again. So does one whose reconcile left a child to
    /// a rebuild. `unbuilt` says whether keys were given back, so its id stays in the set (§2).
    Worked { unbuilt: bool },
    /// The demand was read and nothing changed.
    Settled,
}
```

- **One owner.** `LazyChildren<K>` is the only record of which child sits at which key, for a
  built child, a child a lease keeps and a pinned child alike. The render object holds no set
  of children of its own (Flutter's `_keepAliveBucket`): it reads the key of a child from the
  child's parent data (§4).
- **A sorted buffer nothing is inserted into.** A lookup by key is a binary search by `Ord`. A
  lookup by child, which `resident_slot`, `forget_child` and the leases use, is a scan of the
  buffer, as `SparseChildren::forget` scans its map on `main` (`sparse_children.rs:111-117`).
  The three writes are whole passes over the buffer:
  - the eviction keeps or drops each resident in place, in one pass;
  - a building service merges `residents` with the wanted keys, both ascending, into `spare`,
    mounting each new child as the merge reaches its key, and swaps. A table scrolled along its
    columns gains one cell in the middle of every row, and the merge writes them in the same
    pass as a list's rows appended at an end;
  - a reconcile writes the survivors into `spare` and swaps before the first update or mount
    runs, as `main` fills its fresh map first (`sparse_children.rs:476-490`), and merges the
    children it mounts as a building service does. It runs when the delegate changed
    (`needs_resident_refresh`, `sliver_adaptor.rs:752`), not on a scroll, and there it replaces
    the `BTreeMap` and the four vectors `main` builds.

  A guard finishes a merge that unwinds: it appends the residents not yet copied and swaps, and
  moves the wanted keys no merge had passed into `unbuilt`, with no call of the builder. So on
  every exit the map holds every child that mounted, and `unbuilt` and `declined` hold what
  `restore_unserved` hands over.
- **Its bound is the application's, not the frame's.** The map holds the keys the committed
  region contains and the builder answered, at most the object's window, and the children a
  lease keeps outside it. ADR-0056 states that second set as "unbounded and user-controlled":
  nothing caps how many children a page holds, and this record adds no cap. A resident the
  region does not contain and no lease keeps leaves in the service that reads the region (§6
  says when that service runs).
- **The cap is the host's, and it counts builds.** A building service builds at most
  `MAX_BUILT_PER_SERVICE` children, 1,000. A key the builder declines is no build, and neither
  is a key that is resident. Once a service has built its thousandth child it calls the
  builder for no further key: it moves the keys it has not reached into `unbuilt`, gives them
  back with `restore_demand` and answers `Worked`, and its id stays in the set (§2 item 8). So
  a service leaves a key unbuilt only when it built 1,000 children, and a service that built
  fewer called the builder for every key it took that is absent, that its source holds and that is
  not past a declined key
  that ends its source. The count is in `LazyChildren<K>`, the one
  body every host shares, and the constant is flui-rendering's, so the harness of
  flui-objects, which plays the host, builds by the same number.
- **Why 1,000.** It is the window an object of `main` already has built in one service where its
  count means "none" (`sliver_grid.rs:94-109`), so every row of the harness that builds that
  window keeps its expectation. By the measurement that file records, about 30 µs a tile
  (`:87-89`), a service is about 30 ms of builds and a frame's six about 0.2 s. A full-screen
  table of 80 by 20 pixel cells at 1920 by 1080 is 24 by 54 cells, 1,296: two services of
  its first frame.
- **The shown keys are built first.** When a service took more keys than the cap, it merges
  twice: first the wanted keys its region shows (`KeyRegion::shows`, §1), ascending, then,
  with the builds the first merge left, the others, ascending. A window that lacks more
  children than a frame builds so fills from what the viewport shows, and the keys of its
  cache extent wait for a later service. A service that took at most 1,000 keys reaches each
  of them and merges once. A merge is one pass over the buffer, beside up to a thousand
  builds.
- **The contract with the build owner names no key.** `dyn ChildManager` takes the pass kind
  and names a resident by its `ElementId`; the manager reads its own demand (§2). A position
  leaves and enters it only as a `LazySlot`, the one type that holds every key (§4), and the
  manager reads its key back with `LazyKey::of_slot`. The build owner's two grouping tables, its
  set and list of affected ids and its list of managers (`child_requests.rs:186-217`) go: the
  service copies the pipeline's set of hosts into a buffer it keeps and, for each id, clones
  the manager's `Rc` out of the registry and drops the registry's borrow before it calls
  `service`, as `main` does for the whole list at once.
- **One body per key type.** `LazyChildren<K>` names no render type: the manager of a render
  type `R: LazyRender` takes the demand, calls `LazyChildren<R::Key>`, and applies the declined
  keys and the pinned keys to `R`. `LazyRender` is what a two-axis viewport implements with
  `Key = CellIndex`; `LazyMultiBoxRender` keeps what the one adaptor element of ADR-0053 needs
  of a sliver.
- **A demand is reached through its object, by whoever holds the pipeline.** The six objects
  are types of flui-objects and their host is flui-view, which implements `LazyRender` for each
  of them as it implements `LazyMultiBoxRender` on `main` (`sliver_adaptor.rs:1305`), by
  forwarding to two public inherent methods, `demand_mut(&mut self) -> &mut LazyDemand<usize>`
  and `demand(&self) -> &LazyDemand<usize>`, which `region` reads.
  No type can keep `demand_mut` to the host across the two crates, and none does on `main`,
  where `PipelineOwner::take_pending_child_requests` is public and takes the requests of every
  sliver. The reach is narrower here, one object behind a checkout, and a foreign `take` has a
  stated outcome (§2 item 8) where `main` drops the requests. The documentation of `demand_mut`
  says it is the host's, and the preflight of the first change lists its callers: the six
  implementations in flui-view and the harness of flui-objects.
- **`Settled` is no progress.** `Worked` is what marks the host for layout
  (`child_requests.rs:359-361`) and what the fixpoint counts as a band pass
  (`layout_builder.rs:639-642`). `Settled` marks nothing, spends no pass of ADR-0308 and owes no
  frame. No third answer exists: a host whose demand cannot be read is a `BUG:` (§2 item 8).
- **A declined key is work once.** `decline` answers an impact only for a key the object did
  not hold as declined, so the service that first hears `None` for a key answers `Worked`, the
  pass that follows wants the key no more (§2 item 9), and the service after it answers
  `Settled`. A host whose builder declines every key comes to rest after those two services.
- **What a declined key means is the object's, and the host asks one thing of it.**
  `LazyRender::ENDS_AT_DECLINE` says whether a declined key ends the source. For each of the
  six objects it does (ADR-0053 item 3): a service calls the builder for no key above the
  least key it declined, as `main` passes over them (`sliver_adaptor.rs:797-799`), and
  `decline` clamps the count, which puts those keys past the end of the source, so they are
  neither built nor given back. For an object that answers `false` a service calls the
  builder for every key it reaches, and `decline` records the declined ones in the object's
  demand. The record of the two-axis viewport says what a table lays out for a cell with no
  child.

One service of one host, in order:

1. Read the demand: `take_demand` for `ServicePass::Build`, `region()` for `EvictOnly`.
2. Resolve the held children of the tree into a buffer the host keeps, as step 6 does the pinned
   ones into another
   (`KeepAliveHolds::held_children` and `pinned_children` answer a `SmallVec` of two inline
   entries on `main`, `keep_alive.rs:62`; they write into a caller's buffer instead).
   A wanted key the source no longer holds is dropped here: a layout builder may rebuild the host
   between the layout that wanted the key and this service, with a shorter count.
3. Reconcile, when the delegate changed (§5). A resident whose key the builder no longer
   answers leaves, and its key joins the declined keys of step 6, where `main` clamps the count
   (`sliver_adaptor.rs:770-772`).
4. Evict every resident the region does not contain, no lease holds and no reconcile moved, but for
   a service that reconciled under a region that follows a child: it evicts none (§6). A child left
   that way makes the service answer `Worked`, and a `Build` service that neither reconciled nor built one
   in step 5 evicts the moved ones after it. The leases are resolved again when the reconcile ran,
   since its updates may take or release one
   (`main` does the
   same, `sparse_children.rs:200-208`).
5. `Build` only: merge the wanted keys in, the shown ones first when they are more than the
   cap. A key outside the region was dropped by `retain`, a key that is resident is skipped, a
   key the builder declines goes to `declined`, and a key the cap leaves goes to `unbuilt`.
6. Hand the render object the declined keys (`decline`) and the pinned keys outside the region
   (§6).
7. `Build` only: give the unbuilt keys back (`restore_demand`).

The answer is `Worked` when a step built, evicted or moved a child or an impact of step 6 is not
none, and `Settled` otherwise.

One service pass of the build owner, around them:

1. Clear the keep-alive table's mark of a release (§6), before any host resolves its leases.
2. Copy the ids of `pending_lazy_hosts` into a buffer the build owner keeps. The set is read,
   not taken.
3. For each id the set still holds, serve its manager under the pass's `FirstPanic`, as on
   `main` (`child_requests.rs:311-325`). A building service that returned with no key left
   unbuilt takes the id out of the set. A service that panicked ends the pass at that host
   (`:321-324`).
4. Build the subtrees of the children just mounted (`:336-338`), mark each host that answered
   `Worked` for layout. What left the tree is unmounted after the last pass (ADR-0050 §3).

### §4 A child's key has one source and one mirror

The source is the child's entry in `LazyChildren<K>`. `main` writes the index in four places (the
context table). This section leaves the source, one mirror with one writer, and one table derived
per pass. No element holds a copy, as ADR-0494 decides for every place: "the place comes from the
tree when it is needed", and "an element keeps no copy".

```rust
// crates/flui-rendering/src/lazy/slot.rs

/// The position a lazy host gave a child, carried down to the child's render object.
#[expect(
    clippy::exhaustive_enums,
    reason = "one variant for each implementation of the sealed `LazyKey`: a match that names \
              every key stops compiling when a key is added, which is the reader it has to reach"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LazySlot {
    Index(SliverSlot),
    Cell(CellIndex),
}

const _: () = assert!(size_of::<Option<LazySlot>>() == 3 * size_of::<usize>());

impl LazySlot {
    /// Writes the position into the parent data of a lazy child: in place when the data is of
    /// this slot's kind, and as new data of that kind otherwise.
    pub fn stamp(self, data: &mut ParentDataSlot<'_>);
}

/// The slot `data` carries, when it is the parent data of a lazy child.
pub fn lazy_slot_of(data: &dyn ParentData) -> Option<LazySlot>;

/// Parent data a lazy object reads a child's key from.
pub trait LazyParentData: ParentData {
    type Key: LazyKey;
    fn key(&self) -> Self::Key;
}

// crates/flui-view/src/view/view.rs, on `ElementBase`

/// The position of `child`, a direct child of this element, when the element hosts lazy
/// children and `child` is a resident. Default `None`.
fn lazy_slot_of(&self, child: ElementId) -> Option<LazySlot>;

// crates/flui-view/src/tree/element_tree/

/// Where a child goes under its parent.
pub(crate) enum ChildPlace {
    /// The child's index among the children of a parent that lists them.
    Dense(usize),
    /// The position a lazy host gives. The child's tree slot is 0.
    Lazy(LazySlot),
}

/// In `RenderPlace` (`render_place.rs`), in place of `sliver_slot`: the lazy host the walk
/// stopped at and its direct child the walk came through.
pub(crate) lazy_child: Option<LazyChildOf>, // { host: ElementId, child: ElementId }
```

| Copy | Writer | Read by |
|---|---|---|
| The key in the render child's parent data (`SliverMultiBoxAdaptorParentData::index` and `semantic_index`, and `CellParentData::cell` of the two-axis viewport) | `LazySlot::stamp`, the one function that writes parent data from a position. It is in flui-rendering, beside `lazy_slot_of` and the two parent-data types, and replaces `stamp_sliver_slot` of flui-view (`crates/flui-view/src/element/behavior_commons.rs:97-120`). It is called when a render object is created under a lazy child, when a child moves to another key, and when a subtree arrives under a host | the render object's layout, paint and hit test; the order of a host's render children and the semantics of a lazy child, both through `lazy_slot_of` |
| `KeySlots<K>`, the render object's table from a key to the slot of its child (`LogicalSlotMap` on `main`) | rebuilt from the parent data at the start of every layout pass | that pass |

**The match on a slot is in one crate, and it is exhaustive (the stronger of the two shapes).**
`LazySlot` closes with the sealed set of keys, so it carries the `#[expect]` ADR-0329 asks of a
closed public enum, and `stamp`, `lazy_slot_of`, `of_slot` and `position_in_set`, which answers a
child's place in its semantic set, are the only functions that match
on it, all in flui-rendering. flui-view passes a slot on and never looks inside one. Marked
`#[non_exhaustive]`, the enum would force a wildcard arm on any match outside its crate, and a
wildcard arm is a key the compiler lets a reader forget. A third key type then fails to compile
in the four functions that must learn it and nowhere else.

**How a position reaches the mirror.** Every write has the source in hand or asks the source:

| Operation | Who knows the position | What it writes |
|---|---|---|
| A render object is created under a resident, in the first build that follows the service (ADR-0494; `crates/flui-view/src/element/render_custody.rs:175-177`, `:204-206`) | the walk for a place names the host and its direct child, and the host answers `lazy_slot_of(child)` from the map | `LazySlot::stamp` on the new render object |
| A reconcile moves a child to another key (§5) | the manager, which writes the map's entry | `LazySlot::stamp` on each first render descendant of the child, then the reorder of the host's render children, in one tree operation (ADR-0052 item 2) |
| A failed resident is replaced | the manager answers `resident_slot(failed)` before the failed subtree goes | the replacement mounts at `ChildPlace::Lazy(slot)` and is seated in the map; its render object is created by its first build, the first row |
| A keyed child is grafted into the host (a GlobalKey retake inside a service) | the manager, which hands `ChildPlace::Lazy(slot)` to the mount; `RetakeDestination` holds it | `LazySlot::stamp` on the render objects the subtree brings, from the value |
| A subtree is grafted under an element inside a resident | the walk for a place and the host, as in the first row | the same stamp |
| A child is evicted, forgotten or retired with its host | nobody | nothing: the element and its render objects are removed |
| A resident is grafted out of the host | the host forgets it (`forget_child`, `crates/flui-view/src/owner/element_owner.rs:823-844`) | its render objects take the parent data of their new parent |

**A question outside a service, a value inside one.** The manager is mutably borrowed for the
whole of its `service`, which is when its children mount and update, and an update of a resident
asks for the place of its render object (`crates/flui-view/src/tree/element_tree.rs:347`,
`mounting.rs:683-693`). On `main` the host element answers that walk from a copy its behaviour
keeps so that no borrow is needed (`sliver_adaptor.rs:955-962`). Here the walk for a place does
not ask: it records the host and the child, which the parent-data lookup of an update does not
read. The two readers that stamp ask `lazy_slot_of` afterwards, and each runs with no service of
that host on the stack:

- a creation runs in a first build, and the build owner builds the children a service mounted
  after every service of the pass returned (`child_requests.rs:336-338`). An update inside a
  service reconciles no descendant: `ElementBase::update` has no tree to mount into;
- a relocation under an element inside a resident runs in a rebuild of that element.

Inside a service the manager holds the position and hands it down by value: the rows of the
table above where the manager knows the position. A `lazy_slot_of` that finds its manager
borrowed is a `BUG:` that names the host: the readers above are the whole list, and a new one
is written against this paragraph. The map is read by child in two more places on `main`, both
outside a service, and they stay: the walk of a host's owned children
(`crates/flui-view/src/tree/element_tree/removal.rs:117-131`) and `forget_sparse_child`.

**The tree slot stops being a position (option 21).** On `main` a lazy child is mounted at the
tree slot equal to its index. A `CellIndex` does not fit a `usize` slot, so a tree slot that
stayed the position would be the source for a list and absent for a table, and every reader
below would have two forms. A lazy child's tree slot is 0, and each reader of it on `main` has
this replacement:

| Reader on `main` | What it reads | Replacement |
|---|---|---|
| The walk for a place, `render_place.rs:46-48` | `element.sliver_slot_for_child(node.slot())` of the host | it records `LazyChildOf { host, child }`. The slot is asked by the readers that stamp, below |
| The creation of a render object, `render_custody.rs:175-177`, `:204-206` | `place.sliver_slot` | `host.lazy_slot_of(child)` and `LazySlot::stamp` |
| The order of a host's render children, after a build (`render_children.rs:56-59`, `:79`) and after a relocation (`:204-246`) | the arriving elements' `render_place(..).sliver_slot`, and the other children's `SliverMultiBoxAdaptorParentData::index` by a downcast, sorted by `(index, RenderId)` | the arriving elements' slot, from the destination's `ChildPlace::Lazy` or from `lazy_slot_of`, and the other children's `lazy_slot_of(parent data)`, sorted by `(LazySlot, RenderId)`. The order is `LazySlot`'s `Ord`: by index, or by row and then column. No downcast names one parent-data type, so a table's children are ordered as a list's are |
| The mount, `sparse_children.rs:656-696` (`:675-683`), and `mounting.rs:240-250` | the index, passed as the tree slot | `insert_at`, `mount_or_substitute` and `update_or_substitute` take a `ChildPlace`. The host passes `Lazy(slot)`, and a reconcile of listed children passes `Dense`. The public `insert` keeps its `usize` and is `insert_at` at a `Dense` place |
| `relocate_sparse_child(id, new_slot)`, `render_children.rs:457-466` | writes the tree slot | `relocate_lazy_child(id, LazySlot)` stamps the child's first render descendants and marks the host for the reorder; it writes no element |
| The GlobalKey retake, `global_key_retake.rs:114-119`, `:219`, `:323` | `RetakeDestination::slot`, the index | `RetakeDestination` holds a `ChildPlace`. Only a host's own mount builds a destination under that host, with `Lazy(slot)`; any other destination is `Dense` |
| The stamp of a moved child, `sparse_children.rs:968-990` | `host.sliver_slot_for_child(index)`, the semantic mapping the behaviour keeps | the manager composes the `LazySlot` it hands to the mount and to the stamp. `SemanticSetMapping` moves from the behaviour to the manager, beside the builder it arrives with: the behaviour held it only because the tree asked the element while the manager was borrowed |
| The replacement of a failed resident, `crates/flui-view/src/owner/build_owner/build_pass.rs:263-271`, `:558-560` and `sparse_children.rs:765-828`, `:1026-1042` | the failed element's tree slot as the index: `holds_resident(index, failed)`, `tree.insert(.., index)`, `seat_resident(index, ..)` | `resident_slot(failed)`, read from the map before the failed subtree is removed, is the check that it is a resident and the place of the replacement: `forget_child(failed)`, the removal, `tree.insert_at(.., ChildPlace::Lazy(slot))`, `seat_resident(slot, replacement)`, the order `main` has (`:797-808`). `holds_resident` goes |
| A lazy child's place in its semantic set, `crates/flui-rendering/src/pipeline/owner/semantics.rs:1738-1742`, and the record of a kept subtree, `semantics/kept.rs:159`, `:209`, `:229` (ADR-0483) | `SliverMultiBoxAdaptorParentData::semantic_index` by a downcast | `lazy_slot_of(parent data)`. The kept record holds the `Option<LazySlot>` and compares it whole, so a cell that moved to another row is not kept as the cell it was |
| `RecoveredAt::Substituted { slot }`, `crates/flui-view/src/owner/recovered_panic.rs:181-195`, `:442-452` | the tree slot | the variant gains `lazy_slot: Option<LazySlot>`; `slot` is 0 for a lazy child |
| `RecoveredAt::LazyDelegate { index: Option<usize> }`, `recovered_panic.rs:202-209` | the index the builder was called with | `slot: Option<LazySlot>`, the position the builder was called with |
| The reconcile event and the observer's `ElementMounted`, `mounting.rs:657-676`; `ElementMoved`, `global_key_retake.rs:380-387`, `:408-414` | the tree slot | 0 for a lazy child. flui-foundation, which defines the observer's events, is below flui-rendering and cannot name a `LazySlot`, so its documentation says what the number is: `crates/flui-foundation/src/observe.rs:34` ("Slot index under `parent`"), `:81` ("Its slot under `parent` after the move") and `:71-72` ("the element's parent/slot edge") gain "0 for a child a lazy host builds on demand, whose position is the host's" |
| The replay of the mounted tree to a late observer, `ElementTree::replay_mounts` in `element_tree.rs` | `node.slot()`, for the listed children and then the children a host owns | it replays each resident of a host with slot 0, in key order, as the live event reports it |
| The inspector, `crates/flui-view/src/inspect.rs:119` | the tree slot | it prints the host's `lazy_slot_of` beside `slot` for a resident |
| `Harness::children_of`, `crates/flui-testing/src/widgets/harness.rs:462-473` | sorts the children of a parent by `node.slot()` | under a lazy host every slot is 0 and that order is the order of ids. It sorts by `(lazy_slot_of(child), node.slot())` of the parent, which is the position under a host and the slot elsewhere |

Two expectations read the tree slot as the index and change with it:
`crates/flui-view/tests/lazy_update_containment.rs:159` (a helper that sorts residents by
`node.slot()`) and `:316` (`slot` equal to `PANICKING_INDEX`). Each reads the host's
`lazy_slot_of`, and the record's `lazy_slot`, in its place. The old expectation was not wrong: it
read a copy this record removes.

**What changes in the public API** of flui-view:

- `ElementBase::sliver_slot_for_child(logical)` (`crates/flui-view/src/view/view.rs:731`) and
  the behaviour's method of that name are removed; `ElementBase::lazy_slot_of(child)` takes
  their place. A caller that held an index and asked for its slot now holds a child and asks
  for its position.
- `ElementBase::hosts_sparse_children` (`view.rs:742`) becomes `hosts_lazy_children`, with
  `enclosing_sparse_child`, `relocate_sparse_child` and `forget_sparse_child` inside the crate,
  so no name teaches the type `SparseChildren` after it is gone.
- `ElementNode::slot()` answers 0 for a child of a lazy host, where it answered the index.
- `SliverSlot` gains `PartialOrd` and `Ord`, by its index and then its semantic position.

**The cost of a question.** `resident_slot(child)` scans the host's buffer, at most the residents
of one window. It is asked once for each render object created under a resident and once for
each subtree that arrives under one, never in a settled pass, and a creation costs a build
beside which a scan of a window's residents is small. A table of several thousand resident cells
that mounts a thousand in one service scans a few million entries in that service: the cost
grows with the window times the cells mounted, and not with the table. The cure is a second
buffer sorted by child, and the change that brings the two-axis viewport lands with the
measurement that says whether it is needed ("What each change builds").

**`LazySlot::Cell` carries no semantic position of its own.** A list's `SliverSlot` holds one
because a list has children that are no members of its set, separators, so a child's place in
the set differs from its index. A table publishes a cell's row and column, which are its key:
flui-semantics has the row (`aria-rowindex`), and the record of the two-axis viewport says what
it publishes from the key. A table whose builder yields cells that are no members is the case
that gives the variant a second field, and the `const` assertion is what says the slot then
grows.

### §5 State follows the item's identity, not its position

A position key says where a child sits. What keeps the state of an item whose position changed
is the view key, by ADR-0052 item 1, read with a key in place of an index:

```rust
pub type ItemBuilder<K> = Rc<dyn Fn(K) -> Option<BoxedView>>;
pub type FindKey<K> = Rc<dyn Fn(&dyn ViewKey) -> Option<K>>;
```

1. **Which residents a reconcile updates.** Every resident the region holds, every resident a
   lease holds or a pin holds outside it, and every keyed resident, wherever it sits. A held
   child outside the region reconciles like one inside it (ADR-0056, "A held child reconciles
   like a resident"): it persists, so it must show its current data, and the update is what may
   release its hold. A keyless resident outside the region that nothing holds is carried over
   without a build, since the eviction that follows drops it.
2. **How a view finds its resident.** The reconcile builds the view at the key of each of those
   residents and at the key `find_key` answers for each keyed one, matches each built view to
   the resident with an equal view key wherever that resident sat, and writes the result into
   `spare`.
3. **Two keyed children that trade keys are swapped.** Each is matched before either entry is
   written, and both are written into a map that held neither, so no entry is overwritten by
   the move of another (Flutter's #141101).
4. **An insertion before a keyed child moves it.** The child is matched at its new key, its
   entry of the map and its render child's parent data are written in one tree operation (ADR-0052
   item 2, §4), and its element, its state and its render object are the ones it had.
5. **A lease and a pin need no update.** A keep-alive lease names the element that holds it
   (ADR-0056), and the host finds the resident that element lives in on each service, so a held
   child that moved is held at its new key. The pinned keys are derived after the reconcile
   (§6).
6. **A child without a view key stays at its position.** After an insertion above it, its
   element shows the item that now sits there. That limit is ADR-0052's and is stated on the
   builder's documentation.
7. **A keyed child whose new key is outside the region keeps its state only under a lease.**
   `find_key` finds the child wherever its item went, and the reconcile moves it there. It is judged
   by its new key once a service after the reconcile builds nothing (§6): inside the region it
   stays, and outside it stays only while a lease or a pin holds it. Without one it is evicted, and
   its state with it, as a row that scrolls out is.

The reconcile runs before the eviction (ADR-0052), so a keyed child that moved into the region
is found before the pass decides what leaves.

**The names an application sees.** `FindKey<K>` is the one type of the callback, and it
replaces the three aliases of `main`: `FindIndexByKey` in `sliver_adaptor.rs:84` and in
`crates/flui-widgets/src/scroll/sliver_list.rs:24`, and `FindIndexByKeyRef` in
`sparse_children.rs:569`. The builder methods keep the name that says what the application
answers: `find_index_by_key` on `SliverMultiBoxAdaptor`, `ListView`, `GridView` and the other
index-keyed widgets (`sliver_adaptor.rs:529`, `list_view.rs:238`, `grid_view.rs:195`), where the
answer is an index, and `find_cell_by_key` on the two-axis view. No application edits a call.
`LifecycleHook::LazyIndexLookup`, whose label is `find_index_by_key`
(`recovered_panic.rs:113`, `:137`), is renamed `LazyKeyLookup` with the label `find_key`: the
record is written by code that is generic over the key.

### §6 A lease, a pin and the kept key

- **A lease is owned by the build owner's keep-alive table** (`keep_alive.rs:75`), by holder.
  No copy of it is keyed by position.
- **The pinned keys are derived, not stored by the host.** After the eviction of each service
  the host takes the pinned children it resolved, keeps those that are its residents at a key
  the region does not hold, and calls `R::set_pinned(&[K])` with their keys in ascending order.
  A pinned child inside the region is not in the slice: the region's walk lays it out, and a
  key in both would be laid out twice. `main` filters by its band the same way
  (`sliver_adaptor.rs:875-882`). The render object keeps the slice in a `PinnedChildren<K>`, a
  sorted inline buffer, and lays those children out outside its region (ADR-0265). On `main` the
  hand-over is a `BTreeSet<usize>` built by the host and cloned by the object.
- **A host watches the table from its mount to its unmount.** The table keeps, by host element,
  the `LocalRenderInvalidationHandle` of each lazy host's render node. The host registers it at
  the seam that registers its manager, in the first build that creates its render object
  (ADR-0494), where `main` has it from the first service on (`sliver_adaptor.rs:883-886`). A
  handle serves one attachment of its node, so each service writes the entry again: a host that
  a `GlobalKey` moved is watched again from the layout that follows the move.
  `forget_holder` drops the entry when the host unmounts (`keep_alive.rs:202-205`), and a handle
  whose node has detached refuses its mark. The set is bounded by the lazy
  hosts mounted.
- **A release lays the watching hosts out.** The table marks every watching host for layout
  when a pin is taken or released, as on `main` (`keep_alive.rs:122-141`), and when a holder's
  last lease ends, which `main` does not do. That second case has two entries, the `Drop` of a
  lease that leaves its holder with none (`:372-388`) and `forget_holder` for a holder that
  unmounts with leases (`:195-209`). A release that leaves its holder holding marks nothing.
- **Any number of releases between two services mark each host once.** The table holds one
  flag: a release that finds it clear sets it and marks the hosts, and a release that finds it
  set does nothing. The build owner clears it at the start of each service pass, before any
  host resolves its leases (§3), and that pass runs after every layout of a frame, with or
  without a host in the set.
  - A release the flag swallowed is not lost. The first release marked the host, the host's
    layout commits and records it (§2 item 5, a pass whose region is unchanged included), and
    the service that follows resolves the leases as they are then, the later releases among
    them.
  - A release after the flag was cleared marks again, so a hold that ends during a service or
    after it is served by the next pass.
  - A page that unmounts frees every holder under it in one rebuild. On `main` each pin among
    them walks every watcher and allocates two lists (`:126-135`); here the first walks them and
    the rest read a flag.
  - The handles are copied into a buffer the table keeps: the buffer is taken out of the table,
    filled, marked from and put back, so a mark allocates nothing once the buffer has grown and
    no borrow of the table is held while the render side records the mark and asks for a frame.
- **So a released child leaves in the next frame, with no scroll.** The mark lays the host out,
  its pass commits and records the host, and the service that follows finds the child outside
  the region with no lease and evicts it. This closes, for every lazy host, the limit ADR-0056
  states under "Releasing the last hold does not itself schedule anything". That record left it
  open because a rebuild of the holder did not reach the sliver's layout; the handle of ADR-0265
  reaches it, and this record uses it for every lease. Nothing but the keep-alive table says a
  child is held, and the render object has no set of its own that could still name the child,
  which is the disagreement behind Flutter's #138977.
- **What a release costs.** One layout of each lazy host of the tree, and a service that reads
  each demand and changes nothing where nothing was released, however many holds ended. The
  table does not know which host a holder sits in, since it resolves that through the tree when
  a service asks (`keep_alive.rs:66-75`), and a `Drop` has no tree to ask.
- **The kept key is part of the region.** A list with a stuck header states
  `IndexBand::new(band).keeping(header)`, whether the header lies in the band or outside it. The
  host builds and keeps a key because the region holds it, and no longer reads
  `kept_outside_band()` back from the render object.
- **A child that moved is judged by a region that knows where it stands.** A list keeps its extents
  by key. After a reconcile the first region is of a layout that read the extents of the items that
  stood at those keys before, so it may leave out a row the viewport shows: two short rows put in
  under a tall one move the next row past the band, and once they are measured it is in sight
  again. So a child whose key a reconcile changed stays through the services that build a wanted
  key, each of which answers `Worked`, and the first later one that builds none judges it. What it
  costs is a pass for each such service, where a moved child is outside the region, and the
  children it keeps are those that stood when the data changed. Every other child leaves at once,
  and before the wanted keys are built, so an item under a `GlobalKey` still goes from one list to
  another in one frame with no report.
  A service that only evicts, at the end of a frame whose passes ran out, builds nothing and so
  judges no moved child: the wanted keys are still owed, and the service after the frame builds them.
  A moved item under a `GlobalKey` that another list builds in those passes, from data that holds
  the item in both lists, is a duplicate and is reported as one.
- **A stuck header is kept through data that moves after the layout.** A layout builder may
  rebuild the host between a layout and its service, and the region then names the key an item had
  under the older data, which may be the key another item has now though no child moved. So where
  the region follows a child, a service that reconciled evicts nothing: when it holds a child the
  region does not, it answers `Worked`, and the service after the next layout judges them all by a
  region of the current data. That costs a pass where a change of the data moves a child of such a
  list out of its band.

### §7 The offset index is keyed by a dense ordinal and names no key

`Virtualizer` stays what ADR-0003 §1 made it: a tree of extents over a dense run of `usize`
ordinals along one axis, with no child, no element and no `LazyKey` in
`flui_rendering::virtualization`.

- A list's ordinal is its key. A grid computes its offsets from its delegate and has no index
  (`sliver_grid.rs:11`).
- A two-axis viewport projects a `CellIndex` onto one ordinal per axis: `row` on one,
  `column` on the other. Cells of one extent need no index; rows or columns of
  varied extents take one `Virtualizer` per axis.
- A structural edit reaches an index as a `splice` (ADR-0417), which carries the measured
  extents of the rows that moved in `O(log n)`. No measurement is cached by item identity.

### §8 What each piece of state is owned by

| State | Owner | Copies on `main` | What each becomes |
|---|---|---|---|
| The keys a pass wants | the render object's `LazyDemand<K>` | the arena's `pending_child_requests`, the owner's `pending_child_requests`, the build owner's `requests_by_sliver`, the slice handed to `service` | the committed keys of the demand, swapped into the host's buffer by `take` and given back by `restore` when a service did not build them, at its cap or in a panic; the three transport copies are removed |
| The region a pass keeps | the same `LazyDemand<K>` | the arena's `pending_retain_bands`, the owner's `pending_retain_bands`, the build owner's `bands_by_sliver`, the two arguments of `service`, the default `(0, usize::MAX)` | `LazyDemand::region`; the copies and the default are removed |
| The keys the builder declined | the render object, in the record its layout reads: its count for a list, its `LazyDemand<K>` for any other object | the host's clamp of the object's count; nothing for a key in the middle of a window | `LazyRender::decline`. A list's count stands until an update sets it; a demand's declined keys leave with the region that held them and are forgotten when the builder, the key lookup or a count is replaced (§2 item 9) |
| Which keys of a region the viewport shows | the render object, as part of the region it commits | none: the host builds every request in the order it was made | `KeyRegion::shows` (§1), read by a service that took more keys than it may build (§3) |
| How many children a service has built | the host's `LazyChildren<K>`, a count of the service under way | none: a service builds every request | counted against `MAX_BUILT_PER_SERVICE`; the keys left go back to the demand (§3) |
| Which hosts have a demand no host served | the pipeline owner's `pending_lazy_hosts` | implied by the two sinks, then the build owner's set of ids, `affected_ids` and `manager_rcs` | one `SlotSet<RenderId>`, lent to the walk; an id leaves it when a building service of its host returned with no key left unbuilt, or its node is removed |
| Which child sits at which key | the host's `LazyChildren<K>` | `SparseChildren::by_logical_index`, the tree slot, the parent data's `index`, `LogicalSlotMap` | the map, the mirror and the per-pass table of §4; the tree slot is 0 and no element holds a copy (ADR-0494) |
| The semantic position of a list's child | the manager's `SemanticSetMapping` | the behaviour's `semantics` field, asked through `sliver_slot_for_child` | the manager composes `LazySlot::Index` from it; the behaviour's field and the trait method are removed |
| The key kept outside the band | the render object, as part of the region it commits | the object's `kept_outside_band` field, `LazyMultiBoxRender::kept_outside_band()`, `KeptOutsideBand::index` | `IndexBand::keeping`; `KeptOutsideBand`, renamed `KeptOutsideRegion` with the map's method, keeps the held children and their resident |
| A keep-alive lease and a pin | the build owner's `KeepAlive` table, by holder | none by position | unchanged |
| The hosts a release lays out | the same table, by host element | `pin_watchers`, written on every service | written when the host's manager is registered, removed when the host unmounts |
| Whether a release marked the hosts since the last service | the same table, one flag | none: every pin's release walks the watchers | set by the first release, cleared when a service pass starts (§6) |
| The held and the pinned children of a service | resolved from the table and the tree on each service | two `SmallVec` of two inline entries, returned by value | two buffers the host keeps |
| The pinned keys | derived by the host on each service | the host's `BTreeSet<usize>`, `PinnedChildren::indices` in each of six objects | a slice handed to `set_pinned`, and the object's `PinnedChildren<K>` |
| An item's identity and its state | the view key and the element (ADR-0052) | `FindIndexByKey` twice, `FindIndexByKeyRef`, the reconcile's hash index over view keys | `FindKey<K>`; the hash index stays, since a view key is a value the application supplies |
| The extent of a row or a column | the `Virtualizer` of the render object | none | unchanged (§7) |
| The window an object serves for a count that means "none" | the object, `UNBOUNDED_SENTINEL_WINDOW` in `sliver_grid.rs` | none | unchanged, and held at or under the cap of a service by a `const` assertion (§2 item 7) |

### §9 Failure paths

- **The builder or `find_key` panics.** Each call is contained per key as on `main` (ADR-0052
  items 4 and 5): the key gets the error view, the other keys of the pass are built, and the map
  holds every child that mounted. The error view is a child the service built and counts
  toward its cap.
- **A service unwinds.** A panic that is not contained, the mount of the error view itself, leaves
  `service` through the guard of §3. Three records are then
  put right, each by its owner, before the panic goes on:
  - **the map** holds every child that mounted: the guard finished the merge without the
    builder;
  - **the demand** gets back the keys the service took and did not build, and the object is
    told the keys the service had declined. The build owner catches the service under the
    pass's `FirstPanic`, as on `main` (`child_requests.rs:311-325`), and calls
    `restore_unserved` on the manager that panicked, which lends itself the object, hands it
    `declined` (`LazyRender::decline`) and gives `unbuilt` back (`LazyDemand::restore`). A
    pass that committed since the `take` stands, since it is the later statement (§2 item 3),
    and the keys given back are dropped;
  - **the set** still holds the host: an id leaves it only after `service` returned with no
    key left unbuilt (§2 item 8). The hosts the pass had not reached are in it too, with their
    demands untaken.

  The build owner then marks for layout the failed host and each host that answered `Worked`
  before it, as `main` marks every sliver whose requests it took (`:340-349`), and resumes the
  first panic. The next pass of the failed host asks again, and its service finds the keys
  either way: restored, or stated anew. The hosts the pass had not reached need no mark: their
  ids are in the set and their demands untaken, and the service pass of the frame the mark
  asks for serves them. `main` took the requests of every sliver before the first service ran,
  which is why it marks all of them.

  `restore_unserved` calls no builder and mounts nothing: a checkout of the object, its
  `decline` and a move of `Copy` keys. It runs under the pass's `FirstPanic`, which keeps the
  first panic of several (ADR-0281).
- **The layout unwinds or returns early.** §2 item 2: the demand of the last finished pass
  stands. §2 item 5: an object that committed before the walk unwound is in the set, and is
  served. A node whose paint is poisoned by a failed layout (ADR-0478) keeps its demand as any
  node does: the poison is read by paint, and the demand by the service.
- **The render object cannot be lent.** §2 item 8: a stale id is passed over, and a host in the
  set whose manager is registered and whose object is another type or is checked out is a
  `BUG:` that names the id. No path answers "busy" and waits for a frame.
- **No host.** A render object laid out with no manager registered for its id (a host being
  unmounted, a test that mounts the object alone) commits its demand. Its id stays in the set
  while its node lives and the service passes over it, where `main` drops the request
  (`child_requests.rs:211-217`, `:227-230`). The demand is bounded by §2 item 7 and the set by
  the objects alive.
- **The host is replaced.** A new host element creates its own render object, so it has a new
  `RenderId`, an empty map and a demand no pass has committed. The old node's removal takes its
  id out of the set, and nothing of the old host's demand reaches the new one.
- **A resident fails to update or mount.** `resident_slot(failed)` answers its position from the
  map, `forget_child(failed)` vacates the entry, the replacement mounts at that position and
  `seat_resident(slot, replacement)` records it, the order `main` has
  (`sparse_children.rs:797-808`). The position is read from the map and not from the failed
  element, so a child that moved between the failure and its report is replaced where it now
  sits. A replacement whose mount panics leaves the entry vacant, as on `main`, and the next
  pass wants the key again.
- **More children than a service may build.** §3: the service calls the builder for no key
  after its thousandth build, gives the rest back, answers `Worked` and stays in the set. The
  pass that follows lays out every resident and names what is still absent. A frame that runs
  out of band passes paints what is built, and the service after it goes on (§2 item 7).
- **More absent keys than a demand holds.** §2 item 7: the pass records the first million,
  answers `Scheduled` for the rest and stops no walk, and a later pass names them. §2 item 9:
  a declined key past the bound is asked again and declined again, which is no work, and the
  host comes to rest.
- **The builder declines every key.** §3: one service that answers `Worked`, one pass that
  wants nothing, one service that answers `Settled`. Nothing is marked after it and no frame
  is owed.
- **The builder is replaced while keys are unbuilt or declined.** The update forgets the
  declined keys and schedules a layout (§2 item 9). The pass that follows names every absent
  key, and its demand stands over the keys an earlier service gave back (§2 item 3). The
  service after it reconciles before it merges (§3).
- **A lease ends while a layout or a service runs.** The mark is the one a pin's release makes
  on `main` from the same places (an unmount inside a service, a `Drop` inside a rebuild): the
  host is laid out again in the fixpoint or in the next frame, and a service that finds nothing
  to evict answers `Settled`, so no release costs more than one pass of a host. A release
  inside a service pass comes after the flag was cleared, so it marks (§6).
- **A position is asked of a host that is being served.** §4: a `BUG:`. The readers that ask
  run in a first build or a rebuild, after the services of the pass returned.
- **Arithmetic.** A region is built from half-open ranges of `usize`; `IndexBand::keeping`,
  `IndexBand::showing` and `AxisRuns` store bounds and add nothing. The counts that are formed
  are a service's builds and a buffer's keys, each compared with its constant before it grows.
  The projection of §7 reads a field of the key. The arithmetic from an offset to an ordinal is
  the object's.

### §10 The demand in a render object written as its configuration

ADR-0521 is accepted and partly built: `main` has `Render`, `Mounted<T>` and the kind `Through`,
and `BoxLayout`, `SliverLayout` and the other kinds are not built
([`docs/gaps.md`](../gaps.md#accepted-adr-sections-not-built-yet)). Its §8 moves the slivers and
the viewports last, with `LazyMultiBoxRender` and "the sparse children of `flui-view`", and its
§3 already names what a lazy sliver's body is given: `Rows`, "rows by index", and
`Rows::keep(band, also: Option<usize>)`. This section says who owns the demand in that form, so
that the family's move replaces the entry a body calls and no owner.

| In the form of `main` (`RenderSliver`, `RenderBox`) | In the form of ADR-0521 |
|---|---|
| `LazyDemand<K>` is a field of the render object | `Mounted<T>` holds it, beside the output, the memory and the table `E`: a body runs through `&self`, and "nobody has `&mut` access to a mounted configuration" (ADR-0521 §1) |
| `ctx.demand_pass(&mut self.demand)` opens the pass | the walk opens it and lends it inside `Rows` |
| `pass.want(index)` | a row asked of `Rows` that is absent |
| `ctx.retain(pass, IndexBand::new(band).showing(shown).keeping(header))` | `Rows::keep(band, also)`, which is that call without the shown run: `also` is `IndexBand::keeping`, and ADR-0521 §3 gives `keep` no argument for what the viewport shows. A band that states no shown part has its keys built in ascending order (§1), so a body of that form is served so until the change that moves the family gives `Rows` the statement. No owner and no other rule of this record waits for it |
| the pass commits in `retain`, and one dropped without it states nothing (§2 items 1 and 2) | `keep` records the region, and the walk calls `retain` when the body answered `Ok`, with the output and the placements (ADR-0521 §7 point 5). A body that fails, halts with a correction or unwinds commits no demand, by the same rule |
| `LazyRender` is implemented for each of the six objects | it is implemented once, for `Mounted<T>` of a `T` whose children are lazy, and the host of §3 does not change |
| `decline(&[K])` clamps a list's count (§2 item 9) | the element writes "the count it learned from the builder" through `Mounted` (ADR-0521 §3), and that write is a list's `decline` |
| `set_pinned(&[K])` writes the object's `PinnedChildren<K>` | the element writes the pinned keys through `Mounted`, "which marks layout" (ADR-0521 §3), and `Rows` lends them |
| a box states a demand through the same two entries (§2 item 4) | ADR-0521 has no kind for a box that builds on demand, below |

**A box that builds on demand has no kind in ADR-0521, and this record adds none.** Its
`Lazy<E, D>` is a sliver's alone (`InSliver`), and "the kinds `Lazy` in a box" is one of its
compile-fail cases. The record of the two-axis viewport adds that kind to ADR-0521, as the case
ADR-0521 names under "To revisit": "a render object that cannot be written with the kinds of §3".
The table above holds for whatever kind lends a box its `DemandPass<CellIndex>`.

**Which form each change is written in.**

- The first change (§2 to §6 for the index key) keeps the lazy slivers in the form they
  have on `main`. They are no new render objects, and their family moves whole and last
  (ADR-0521 §8), after `SliverLayout` and `Rows` exist.
- The family's move then replaces `demand_pass` and `retain` in every body by `Rows`, moves the
  `LazyDemand<usize>` fields into `Mounted`, and deletes the implementations of
  `LazyRender` for the one. The host, the map, the set of hosts and the keep-alive table are
  untouched: none of them names the form of the render object.
- The two-axis viewport is a new render object, and "new render objects are written in the new
  form from the change that brings it" (ADR-0521 §8). Its record names the form: a `BoxLayout`
  over the kind that record adds or, while `BoxLayout` is not on `main`, a `RenderBox` over
  `demand_pass` and `retain`. Either states its demand through §2 and is served by the host of
  §3.

### What acceptance writes, and what each change rewrites

This record follows the protocol of the spec it belongs to
(`docs/plans/specs/render-object-coverage/tasks.md`, "Execution rules"): the change that
accepted it wrote the `Supersedes:` and `Superseded-by:` pairs, left the text of each
superseded section as it is, and added one bullet per unbuilt section to
[`docs/gaps.md`](../gaps.md#accepted-adr-sections-not-built-yet). The change that builds a
section removes its bullet and rewrites the records it makes untrue.

**The pairs written on acceptance:**

| Superseded | By | For |
|---|---|---|
| [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md) §2 | §2, §3 | `request_child_build(logical_index)` and `emit_retain_band(first, last)`; a child "built after the pass that asked for it and laid out in the next pass of the same frame", which the cap of a service makes true of the first 1,000 it builds. `ChildLayout` keeps its three answers |
| ADR-0003 §3 | §3 | eviction by `SparseChildren::retain_band` over an index band |
| [ADR-0052](ADR-0052-lazy-sliver-child-identity-and-recovery.md) items 1 and 2 | §3, §4, §5 | the index-keyed map and `relocate_sparse_child` writing the tree slot; the reconcile stands |
| [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md) items 1 and 2 | §3 | the members of `LazyMultiBoxRender` and the delegate `{ config, item_count, builder, find_index_by_key }` |
| [ADR-0056](ADR-0056-keep-alive-is-an-element-side-lease.md), "Releasing the last hold does not itself schedule anything" | §6 | the release of a hold that is no pin; its other consequences stand, "The parked set is unbounded and user-controlled" among them |
| [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) §1 | §6 | `set_pinned_indices(&mut self, &BTreeSet<usize>)`, a watch registered on each service, a mark for pins alone and one walk of the watchers for each |

This record supersedes nothing of ADR-0521, ADR-0494, ADR-0483, ADR-0490 or ADR-0529. Of the
first, `Lazy<E, D>`, `Rows` and `Rows::keep(band, also)` stand as written, §10 says what they
hold, and the kind of a box that builds on demand is added to it by the record of the two-axis
viewport. It builds on the second (no element keeps a copy of a place), reads the third's kept
record through a `LazySlot`, and leaves the frame the last two describe as it is.

**The bullets added to `docs/gaps.md` on acceptance,** each removed by the change named:

| Bullet | Removed by |
|---|---|
| ADR-0453 §1, the index forms: `LazyKey`, `KeyRegion` and the keys it shows, `IndexBand` | the first change |
| ADR-0453 §2: the demand, its bound, the set of hosts and the declined keys | the first change |
| ADR-0453 §3: `LazyChildren<K>`, `LazyRender`, the key-free `ChildManager`, the cap of a service | the first change |
| ADR-0453 §4: `LazySlot`, `ChildPlace`, a lazy child's tree slot, the host's `lazy_slot_of` | the first change |
| ADR-0453 §5: `FindKey<K>`, the reconcile over a key | the first change |
| ADR-0453 §6: the watch, the release of a hold, `set_pinned`, the kept key in the region | the first change |
| ADR-0453 §1 and §4, the cell forms: `CellIndex`, `CellRegion` and `LazySlot::Cell` have no render object | the second change |
| ADR-0453 §10: the demand held by `Mounted` and lent by `Rows` | the change that moves the slivers and the viewports to the form of ADR-0521 (its §8) |

**The records the first change makes untrue and rewrites.** Their decisions stand; a sentence of
each names a form that is gone. Lines are those of the head "Context" names:

| Record | Sentence | What it becomes |
|---|---|---|
| [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) (`:36`, `:150-152`) | "the arena exposes sinks (`take_pending_child_requests`, `take_pending_retain_bands`)"; `service_child_requests_evict_only` "applies the last pass's retain bands with no builds" while "the build requests stay queued for the post-frame service, which builds them for the next frame" | the walk records the hosts that committed a demand; the evict-only pass applies the region of each, the wanted keys stay in the demand, and the service after the frame builds up to its cap of them |
| [ADR-0048](ADR-0048-frame-transaction-boundary.md), "Lazy delegates are bounded separately" (`:167-168`) | "A mounted-item builder records the host and logical index; `find_index_by_key` records the host with no index" | the builder records the host and the position, a `LazySlot`; the key lookup records the host with none |
| ADR-0053 item 4 (`:63-64`) | "The frame owns the committed band" and "outside the last committed band" | the committed region |
| ADR-0056 (`:131-133`, `:195-196`) | `retain_band`, in "Holds gate band eviction only" and in "`ItemCount::Unknown` can strand a hold" | the eviction of §3 |
| ADR-0265 §2 (`:74-75`) | "Each lazy sliver keeps a `PinnedChildren`", "every attached child whose index is pinned and outside the band" | `PinnedChildren<K>` and a key the region does not hold; the stuck header it sets apart is the region's kept key |
| [ADR-0494](ADR-0494-an-element-s-first-build-creates-its-render-object-configured-in-full.md) (`:87-89`, `:121-122`) | `render_place` "answers the slot of a lazy sliver's direct child on the way"; "a relocation writes only the element's own slot" | the walk names the lazy host and its direct child, and the host answers the child's position; a relocation of a lazy child writes no element |
| `crates/flui-view/ARCHITECTURE.md` (`:66`, `:90`, `:352`, `:565-567`) | "Lazy collection declarations are independent of resident slots", "A lazy element keeps one set of children outside its band", `SparseChildren::reconcile`, and "where that is a lazy sliver, the slot of the sliver's direct child on the way" | restated over `LazyChildren<K>`, the region and its kept key, and the host's `lazy_slot_of` |
| `crates/flui-objects/ARCHITECTURE.md` (`:17`, `:877`, `:1238`) | the row of `RenderSliverFixedExtentList` ("request-strategy retain band"), the table of malformed constraints ("empty retain band `(0, 0)`"), "Lazy slivers lay out a pinned child outside the band" | restated over the demand, `IndexBand` and `set_pinned` |
| `crates/flui-rendering/ARCHITECTURE.md`, "Set positions belong to members and totals belong to collection containers" (`:473-478`) | "The sparse host stamps `SliverSlot { logical, semantic }` into each resident's parent data" | the lazy host stamps a `LazySlot`; for a list it holds the `SliverSlot` |
| `crates/flui-foundation/src/observe.rs` (`:34`, `:71-72`, `:81`) | `ElementMounted::slot`, "Slot index under `parent` (0 for the root)"; `ElementMoved`, "Consumers holding a mirror update the element's parent/slot edge" and "Its slot under `parent` after the move" | each adds that the slot is 0 for a child a lazy host builds on demand, whose position is the host's and is in no event: a mirror orders such children by the order they mount in or asks the tree |
| `ElementTree::replay_mounts` and `visit_mounted`, `crates/flui-view/src/tree/element_tree.rs` | "parent before children, slot order" | the replay walks a host's owned children after its listed ones, in key order, each with slot 0 |
| `Harness::children_of`, `crates/flui-testing/src/widgets/harness.rs:462-473` | its documentation and its sort by `node.slot()` | children of a lazy host in key order, by the host's `lazy_slot_of` (§4) |
| The module documentation of `child_manager.rs`, `sparse_children.rs`, `keep_alive.rs`, `render_place.rs`, `context/layout.rs`, `protocol/erased_layout.rs`, `sliver_protocol.rs` (`:156-185`), `sliver_grid.rs` (`:75-109`) and `layout_builder.rs` (`:72-79`) | the index forms, the two sinks, the watch for pins, the slot a place carries, `ChildLayout` as the outcome of `request_child_build` with a `NoChild` no context answers, a window of any size that one service builds in its frame, the band passes as headroom for an estimate that shifts | rewritten with the code: a window that lacks more than 1,000 children spends a band pass for each thousand |

**The spec lines edited on acceptance,** since this record decides what they left
*proposed*:

| Line | It says | It becomes |
|---|---|---|
| `requirements.md`, the two-axis requirement; `design-parity.md`, "The two-axis viewport" | a vicinity "(column, row)", `Vicinity { column, row }`, "a small list of vicinity rectangles" | `CellIndex { row, column }` and a region that is a product of runs (§1) |
| The same two | a released kept-alive child "is removed in the same pass" | it is removed in the frame its release schedules (§6) |
| `design-parity.md`, the same section | the viewport is a `RenderBox` | the form the record of the two-axis viewport names (§10) |
| `requirements.md`, the acceptance rows | `harness_two_axis_viewport_keeps_a_pinned_vicinity` | `harness_two_axis_viewport_keeps_a_pinned_cell` |
| The same | `harness_two_axis_viewport_swaps_children_moved_onto_each_other` and `harness_two_axis_viewport_removes_a_released_keep_alive_child` among the rows of the flui-objects harness | tests of the two-axis host in flui-view, where the map and a lease exist ("Confirmation") |
| The same | the cost row, "children built and laid out are counted" | the harness row counts keys wanted and children laid out; the builds are held by the two perf scenarios of flui-widgets |
| `tasks.md`, the task "The request strategy takes a key type": its tests | the three tests "in `flui-rendering`'s tests" | tests of flui-view, which owns the map; flui-rendering's are those of "Confirmation" |
| The same task: its files | `context/layout.rs` "and the erased context behind them", `sliver_adaptor.rs`, `sparse_children.rs` | the file set of the first change below; `sparse_children.rs` is replaced by `lazy_children.rs` |
| The same task | "The set kept outside the band (RC38, if it has landed) becomes a set of keys the retain set names" | RC38 has landed: the one index a list keeps is part of its region, and the held children stay resolved from their leases |
| `tasks.md`, the task "Two-axis viewport": its files | no file of flui-rendering, and no test in flui-view | unchanged for flui-rendering, since the first change lands the cell forms there; it gains `crates/flui-view/tests/two_axis_host.rs` and the three perf scenarios with their baseline files ("What each change builds") |
| `tasks.md`, the same task: what it depends on | the key task and the task of the box layouts | it also depends on the record of the two-axis viewport, a task added on acceptance: what a table lays out for a cell with no child, what it publishes from a cell's key, the form of the viewport and the kind that record adds to ADR-0521 (§3, §4, §10) |
| `tasks.md`, "Order and parallelism" | `sliver_adaptor.rs` has one writer at a time, the key task "before or after" the item-effect task | the key task first: nothing but this record holds it back, and the item-effect task waits for two more. The two also meet in `band_parts.rs`, `sliver_list.rs`, `sliver_varied_extent_list.rs`, `sliver_fixed_extent_list.rs` and `sliver_grid.rs`, so the rule of one writer covers those five files too |

### What each change builds

1. **The key and the demand,** in one change, since the two entries every lazy object calls are
   removed by it. Its files:
   - flui-rendering: `lazy.rs` (new), `context/layout.rs`, `protocol/erased_layout.rs` (the two
     entries and the leaf context), `protocol/sliver_protocol.rs` (the sinks, and what the
     documentation of `ChildLayout` says answers it)
     and `protocol/box_protocol.rs`, `storage/entry.rs`, `pipeline/owner.rs`,
     `pipeline/owner/layout.rs`, `subtree_arena.rs`, `construction.rs` and the removal of a node,
     `semantics.rs` and `semantics/kept.rs`, `lazy/slot.rs` (new),
     `parent_data/sliver_variants.rs`, the parent data of a cell, and two paragraphs of
     `ARCHITECTURE.md`.
   - flui-view: `element/lazy_children.rs` (new, with its tests, in place of
     `sparse_children.rs`), `element/lazy_render.rs` (new), `child_manager.rs`,
     `sliver_adaptor.rs`, `sliver_tree.rs`, `sliver_varied_extent_list.rs`, `behavior.rs`,
     `behavior_commons.rs`, `render_custody.rs`, `unified.rs`, `kind.rs`, `view/view.rs`,
     `binding.rs`, `tree/element_tree.rs`,
     `tree/element_tree/{mounting,render_children,render_place,global_key_retake,removal}.rs`,
     `owner/build_owner/{child_requests,build_pass}.rs`, `owner/element_owner.rs`,
     `owner/keep_alive.rs`, `owner/recovered_panic.rs`, `owner/layout_builder.rs` (the
     documentation of the band budget and its log), `inspect.rs`, one lazy render object of the
     `testing` kit whose source does not end at a declined key, and `ARCHITECTURE.md`.
   - flui-objects: the seven files that call the two entries (`band_parts.rs`,
     `carousel/render.rs`, `sliver_fixed_extent_list.rs`, `sliver_grid.rs`, `sliver_list.rs`,
     `sliver_tree/mod.rs`, `sliver_varied_extent_list.rs`), each of which also states the run
     its viewport shows, `virtualized_band.rs`,
     `logical_slot_map.rs`, `pinned.rs`, `answer_settlement.rs`, `sliver/mod.rs`, the harness
     files of "Confirmation", and `ARCHITECTURE.md`.
   - flui-foundation: the three documentation lines of `observe.rs`.
   - flui-testing: `widgets/harness.rs`, for `children_of`.
   - flui-widgets: `scroll/sliver_list.rs`, for its alias of the lookup.

   It lands `CellIndex`, `CellRegion`, `AxisRuns`, `LazySlot::Cell` and the parent data of a cell
   with no render object that uses them, because `LazySlot::stamp`, `lazy_slot_of` and
   `LazyKey::of_slot` name every key and the frozen crate is then edited once. Their user is the
   second change, named here as the follow-up. Its proof is every row of the lazy slivers'
   harness and every lazy-list widget suite passing, with the expectations "Confirmation" lists
   as moved and no other.
2. **The two-axis viewport.** The render object that implements `LazyRender<Key = CellIndex>`,
   in the form its record names (§10), with its element and its widget. Written as a
   `RenderBox`, it edits no file of flui-rendering.

   It lands on a measurement of `resident_slot` (§4), as a condition of the change and not as
   a follow-up. `two_axis_scroll_to_end_small` and `two_axis_scroll_to_end_large` cannot show
   the scan: they grow the table under one window, and the scan grows with the window. A small
   window beside a large one cannot single it out either: 12,800 cells are built by thirteen
   services, whose passes name the window's keys 179,200 times where a window of 800 names
   its keys 1,600 times, and that growth is the cap's (§3). So one window is measured with
   and without the scan. The change adds `two_axis_window_fill` to
   `crates/flui-widgets/tests/perf.rs`, a table of 2,000 by 200 cells mounted into a window of
   160 by 80 cells, and runs it in the form of `LazyChildren<K>` this record gives and in
   one with a second buffer sorted by child. If the scan costs over 5% more instructions, the
   change lands with the second buffer; if not, it lands without. Its body reports both
   counts, and the scenario stays with the baseline of the form that landed, held by
   `Baselines::hold_measured` with the cells built as its work counter.

The lazy slivers move to the form of ADR-0521 in the change that moves their family (its
§8), which is no change of this record: §10 says what that change replaces.

**Rules the code tasks carry.** No type and no line of the design holds any of these by itself,
so the task that builds the section holds it, with the test or the search named:

- **A test that plays several hosts states which.** The harness of flui-objects serves one lazy
  object (`crates/flui-objects/tests/render_object_harness.rs:11756`). A helper that serves a
  tree of several takes each object's id and its type, and a test of two slivers in one
  viewport names both: no helper guesses the type from the first object it finds.
- **`Harness::children_of` reads the position from the host,** and its change comes with a test
  that fails under the sort by tree slot: three residents mounted out of key order, read back
  in key order.
- **The replay of a mounted tree reports a resident's slot as 0,** held by the test
  `an_observer_attached_to_a_running_tree_is_told_of_the_items_of_a_lazy_list` of flui-view, whose
  expected slots change with it.
- **`ElementNode::slot()` reading 0 for a lazy child is in the changelog,** under `Changed`.
- **A release is coalesced** (§6), held by
  `many_releases_between_two_services_mark_each_host_once`.
- **`demand_mut` has two callers,** the `LazyRender` implementations of flui-view and the
  harness of flui-objects, and its documentation says a third takes what a host is owed (§3).
  It cannot be compiled out behind a `testing` feature: flui-view's implementations are
  production code in another crate. The preflight's search for the name lists its callers.
- **The cap counts builds, and no layout reads it.** `MAX_BUILT_PER_SERVICE` is named by
  `LazyChildren<K>`, by the `const` assertion of `sliver_grid.rs` and by the harness helper
  that plays the host, and the preflight's search for the name lists those three. A `want`
  that counted keys against it would be option 27.
- **Each of the six objects states the run its viewport shows** (§1), held by
  `a_lazy_object_states_the_run_its_viewport_shows`, a contract over their rows.
- **A frame that fills a window is no band that failed to settle.** The fixpoint warns when
  its band passes run out (`layout_builder.rs:664-669`). The first change logs that at `debug`
  when the frame's last service left keys unbuilt, and keeps the warning for a band whose
  services each built all they took.
- **The declined keys are forgotten where the delegate is replaced,** in `on_view_updated`
  beside the write of the regrown count (`sliver_adaptor.rs:1182-1222`), and not in the
  service: a pass between the two would read keys the new builder was never asked for.

**The changelog fragment of the first change** (`changelog.d/<its branch>.md`), since it removes
and renames public items:

- `### Removed`: in flui-rendering, the layout context's `request_child_build` and
  `emit_retain_band` and `PipelineOwner::take_pending_child_requests` and
  `take_pending_retain_bands`, with "state a demand: `demand_pass`, `want`, `retain`" as the
  migration. In flui-view, `ElementBase::sliver_slot_for_child`, with "ask the host for a
  child's position: `lazy_slot_of(child)`"; and `LazyMultiBoxRender::set_pinned_indices` and
  `kept_outside_band`, with `LazyRender::set_pinned` and `IndexBand::keeping`.
- `### Changed`: `ElementBase::hosts_sparse_children` is `hosts_lazy_children`;
  `LifecycleHook::LazyIndexLookup` is `LazyKeyLookup`; `RecoveredAt::LazyDelegate` holds a
  `LazySlot`; `ElementNode::slot()`, and the `slot` an observer or a recovered panic reports,
  is 0 for a child of a lazy host, with its position in the record's `lazy_slot` and the host's
  `lazy_slot_of`;
  a host builds at most 1,000 children in one service, so a window that lacks more
  fills over several passes of its frame, and one that lacks more than 6,000 over several
  frames, each of which lays out and paints every child built so far.
- `### Fixed`: a kept-alive child whose last hold is released leaves in the next frame, where it
  stayed attached until the next scroll.

### Consequences

- Good, because a list's request path holds a `usize` by value from the layout to the map, with
  no hash, no boxed key and no allocation in a settled pass.
- Good, because a two-axis viewport uses the same demand, the same map, the same reconcile, the
  same lease and the same pin as a list, and adds only its key and its region.
- Good, because the requested keys and the kept region are one value with one owner, so the
  orders of events that `main` answers with a default band cannot be written.
- Good, because a demand its host could not read stays where it was stated: a request that
  `main` drops when no manager is registered is kept, and a service that unwinds gives back the
  keys it did not reach.
- Good, because a child's position leaves the tree slot, which removes one of four copies and
  the rule that kept it equal to the others, and no element gains a copy in its place.
- Good, because a kept-alive child whose hold ends leaves in the next frame under every lazy
  host, which closes a limit ADR-0056 left open, and a page that frees many holds at once marks
  each host once.
- Good, because the layout contexts, the erased contexts and the pipeline name no key, so a
  render object that is not lazy sees no new type parameter, and a pass costs two dynamic calls
  where `main` pays one for every key.
- Good, because the body of the service is compiled once per key type and no longer once per
  render type.
- Good, because a frame builds at most 7,000 children of a host between two paints, about 0.2 s
  by the measurement `main` records, where `main` builds a window of any size in one frame, and
  every child that is built is laid out and painted by each of those frames.
- Good, because a builder is asked once for a key it leaves empty, and a host whose builder
  declines every key comes to rest after two services.
- Good, because the owners hold in both forms of a render object: the move of the lazy slivers
  to ADR-0521's form replaces the entry a body calls and leaves the host, the map and the set
  as they are.
- Bad, because the first change edits every lazy render object at once: seven sites that ask
  for a child and fourteen that state a band, in seven files of flui-objects, beside the files
  of flui-rendering and flui-view "What each change builds" lists.
- Bad, because a render object's layout borrows its demand for the length of a pass, so an
  object that passed `&mut self` to its helpers splits its fields or takes the demand out for
  the pass.
- Bad, because the six objects are edited twice: by the first change, and again when their
  family moves to the form of ADR-0521 and `Rows` takes the place of the two entries.
- Bad, because a window that lacks more than 1,000 children fills over several passes, and one
  that lacks more than 6,000 over several frames, where `main` builds all of them in one service.
  A shrink-wrapped grid of 10,001 tiles, which `sliver_grid.rs:87-89` measures at 0.3 s in one
  frame, takes two, and each pass between two services lays out the tiles built so far.
- Bad, because a frame that ends before a window is full shows the children built so far and
  nothing for the rest: the shown keys first, then the cache extent. A grid and a list of one
  extent hold their room, and a measured list holds an estimate that is corrected as they
  arrive (ADR-0051), as on `main` in a frame whose band passes run out.
- Bad, because each of the six objects states one more thing in its region, the run its
  viewport shows, and `Rows::keep(band, also)` of ADR-0521 has no argument for it: a sliver
  moved to that form has its keys built in ascending order until its family's move gives
  `Rows` the statement (§10).
- Bad, because a demand keeps the capacity of its largest pass: a window that once lacked
  100,000 children leaves two buffers of 800 KB with the object, and at the bound a demand
  holds three buffers of 8 MB of `usize` or 16 MB of `CellIndex`.
- Bad, because a window of more than a million empty keys is served short, the same in every
  frame (§2 item 9).
- Bad, because a building service copies the whole map into `spare`: a table of 40 rows by 20
  columns is 800 residents of 24 bytes, 19 KB a service.
- Bad, because the position of a child is asked of its host by a scan of the host's residents
  when a render object is created under it. A service that mounts a thousand cells into a
  table of several thousand scans a few million entries for it (§4). The change that brings
  the two-axis viewport measures it and adds the second buffer where the measurement asks.
- Bad, because the release of any lease lays out every lazy host of the tree once, as the
  release of a pin does on `main`.
- Bad, because an observer's `ElementMounted` and `ElementMoved`, the reconcile event,
  `ElementNode::slot()` and `RecoveredAt::Substituted` report slot 0 for a lazy child, where
  `main` reports its index. A mirror that ordered a host's children by slot orders them by the
  order they mount in, or asks the host. The position is the host's answer, which the two events of
  flui-foundation cannot carry.
- Bad, because a demand stays in a render object whose host never serves it, up to
  `MAX_ABSENT_KEYS` committed keys, and its id stays in the pipeline's set.
- Bad, because `CellIndex`, `CellRegion`, `LazySlot::Cell` and the parent data of a cell are
  public before the object that uses them is on `main`.
- Bad, because a box that builds on demand needs a kind of children ADR-0521 does not list, and
  the two-axis viewport waits for the record that adds it (§10).
- Neutral, because a keyless child still keeps its position and not its item across an
  insertion, as in ADR-0052.
- Neutral, because `ChildLayout` keeps its three answers and no match on it changes. `NoChild`,
  which no context of `main` answers, is answered by a demand that holds a declined key.

### Confirmation

By the compiler:

- **§1.** `LazyKey` is sealed: a trybuild fixture of `crates/flui-rendering/tests/compile_fail/`
  implements it outside the crate and does not compile. It has no `Hash` bound and `CellIndex`
  derives none: a fixture that keys a `HashSet` by a `CellIndex` does not compile.
- **§2.** `retain` takes the pass by value: a fixture that calls `want` after `retain` does not
  compile, and one that commits a `CellRegion` for a `LazyDemand<usize>` does not either.
  `request_child_build` and `emit_retain_band` no longer exist.
- **§3.** `ChildManager::service` has no parameter that holds a key or a band.
- **§4.** The `const` assertion on the size of `Option<LazySlot>`. `LazySlot` is exhaustive,
  with its `#[expect(clippy::exhaustive_enums, reason = "…")]`, and the four functions that
  match on it (`LazySlot::stamp`, `lazy_slot_of`, `LazyKey::of_slot`,
  `LazySlot::position_in_set`) are in flui-rendering and
  have no wildcard arm, so a variant added for a third key fails to compile in each until it is
  handled. flui-view holds no `match` on a `LazySlot`: the preflight's search for
  `LazySlot::Index` and `LazySlot::Cell` outside flui-rendering finds constructions alone.
  `ChildLayout` stays `#[non_exhaustive]`. `ElementBase::sliver_slot_for_child` no longer
  exists, so no code derives a position from a tree slot through it.

By tests of `flui-rendering`, which owns the demand:

| Decision | Test |
|---|---|
| §1, a region's membership, with an empty run and bounds at `usize::MAX` | `an_index_band_holds_its_run_and_its_kept_index`, `a_cell_region_holds_the_product_of_its_runs` |
| §1, the order of a `CellIndex`; §4, the order of a `LazySlot` | `cell_indices_order_by_row_then_column`, `lazy_slots_order_by_index_or_by_row_then_column` |
| §2 item 1 | `retain_drops_the_wanted_keys_its_region_does_not_hold`, `a_demand_is_taken_once_and_in_ascending_order` |
| §2 item 2 | `a_pass_dropped_without_retain_leaves_the_last_demand`, with a child layout that unwinds as one of its cases |
| §2 item 3 | `the_later_of_two_passes_is_the_demand` |
| §2 item 5 | `a_committed_pass_names_its_host_once`, with a pass whose region equals the last and two passes before one read as cases; `a_walk_that_unwinds_keeps_the_hosts_it_recorded`; `a_removed_node_leaves_the_set_of_hosts` |
| §2 item 6 | `an_unwired_pass_commits_nothing`, through `RenderEntry::layout_leaf_only`; `a_box_layout_states_a_demand`, whose box has no child when it is first laid out, so the walk's leaf context is the one that answers |
| §1, the keys a region shows | `a_region_says_which_keys_it_shows`: a band with a shown run and a kept index, a band told no shown part, and a cell region with pinned runs |
| §2 item 7 | `a_pass_names_every_key_its_window_lacks`: 1,500 absent keys are each answered `Scheduled` and all are taken. `a_pass_past_the_bound_records_no_more_and_answers_as_before` asks `MAX_ABSENT_KEYS` keys and two more: both answer `Scheduled`, and `take` answers the first million |
| §2 item 9 | `a_declined_key_answers_no_child_and_is_not_wanted_again`, in ascending order and out of it; `a_declined_key_its_next_region_does_not_hold_is_forgotten`, and one the same region holds is kept; `forgetting_the_declined_keys_makes_them_wanted_again`; `the_declined_keys_stop_at_the_bound`, where `decline` answers `false` for a key it could not hold |
| §2 item 8 and §9, the keys a service did not reach | `restored_keys_are_taken_again`, `a_pass_committed_after_a_take_stands_over_a_restore` |
| §4, the parent data | `lazy_slot_of_reads_an_index_and_a_cell_from_their_parent_data`, and `None` from any other parent data; `a_stamp_rewrites_a_position_in_place_and_keeps_the_layout_offset`, `a_stamp_of_the_other_kind_replaces_the_parent_data` |
| §4, the semantics of a lazy child | the existing rows of the kept semantics subtree (ADR-0483), and `a_kept_subtree_whose_lazy_slot_moved_is_assembled_again` |
| The first target | `a_demand_pass_records_keys_without_the_heap`, in a target whose allocator is `CountingAllocator`, with a pass that reads declined keys as a case |

By tests of `flui-view`, which owns the map:

| Decision | Test |
|---|---|
| §3, a wanted key is built at its key | `a_keyed_request_builds_the_child_for_its_key` |
| §3, the bound of the map | `a_retain_set_drops_only_the_children_outside_it` |
| §3, the merge | `a_service_merges_new_children_between_its_residents`; `a_mount_that_unwinds_leaves_every_mounted_child_in_the_map` |
| §3, the cap | `a_service_builds_at_most_its_cap_and_gives_the_rest_back`: of 2,500 wanted keys a service builds 1,000 and answers `Worked`, the demand's next `take` answers the other 1,500, and the host's id is still in the set. With the cap counted in keys asked, the case below fails |
| §3, a declined key is no build; §2 item 9 | `a_window_whose_first_thousand_keys_are_declined_fills_behind_them`, over the lazy object of the kit whose source does not end at a declined key: of 1,600 wanted keys the builder declines the first 1,200. One service calls it 1,600 times, builds 400 children and answers `Worked`; the next pass wants nothing and lays out the 400; the service after it answers `Settled` |
| §3, a declined key is work once | `a_host_whose_keys_are_all_declined_comes_to_rest`, over the same object: 1,600 keys, all declined. The first service answers `Worked`, the next pass wants nothing, the second service answers `Settled`, marks nothing and owes no frame, and three more frames call the builder for no key |
| §2 item 9, until when | `a_replaced_builder_is_asked_again_for_the_keys_it_declined`: the pass after the update wants the keys again, with no service between; `a_list_ends_at_the_first_key_its_builder_declines`, with a key past it wanted in the same service and its builder not called |
| §3, the shown keys first | `a_service_past_its_cap_builds_the_shown_keys_first`: a region of 3,000 absent keys shows its middle 1,000, and the first service builds those |
| §9, a service that unwinds | `a_service_that_unwinds_gives_its_unbuilt_keys_back_and_keeps_its_host_pending`: of five wanted keys the third mount panics past its containment. The test asserts the two mounted children are in the map, the demand's next `take` answers the keys from the third on, the host's id is in the set, the host is marked for layout, and the panic is the one resumed. With the restore taken out the next `take` answers `None` and the three rows stay absent |
| §9, three hosts in one pass | `a_service_that_unwinds_marks_the_hosts_before_it_and_leaves_those_after_it_untaken`: the first host worked and is marked for layout, the second panics, and the third's demand answers every key it wanted and is served by the next pass |
| §2 item 8, a service that only evicts | `an_evict_only_service_leaves_the_wanted_keys_for_the_next_build` |
| §2 item 8, an id whose node is gone | `a_host_removed_during_a_service_pass_is_passed_over` |
| §2 item 8, no manager | `a_host_without_a_manager_keeps_its_demand_until_one_registers` |
| §3, `Settled` | `a_settled_service_marks_nothing_and_spends_no_band_pass`, which serves a host whose demand changed no child and reads the fixpoint's count of passes and the frame demand |
| §4, a creation | `a_render_object_created_under_a_resident_is_stamped_with_the_hosts_answer`, with a component between the resident and its render element as a case |
| §4, the mount and the move | `a_moved_lazy_child_is_restamped_with_its_new_key` |
| §4, the retake and the order of render children | `a_keyed_child_grafted_into_a_lazy_host_takes_the_slot_its_host_states`, which reads the host's render children in key order after the graft; `a_subtree_grafted_under_a_resident_takes_the_residents_slot` |
| §4, the replacement | the existing `element::lazy_children::reconcile_tests`, and `a_failed_resident_that_moved_is_replaced_where_it_sits` |
| §4, the readers of the tree slot | `the_tree_slot_of_a_lazy_child_is_zero_and_the_host_answers_its_position`; `an_observer_attached_to_a_running_tree_is_told_of_the_items_of_a_lazy_list` |
| §5 item 1 | `a_held_child_outside_the_region_is_updated_by_a_reconcile` |
| §5 item 3 | `two_keyed_children_moved_onto_each_other_are_swapped` |
| §5 items 4 and 5 | `a_held_child_that_moved_is_held_at_its_new_key`, and the existing `keyed_lazy_items_mount_update_and_move_without_copying_a_key` |
| §5 item 7 | `a_keyed_child_moved_outside_the_region_stays_only_under_a_lease`, with and without the lease |
| §6, the pinned keys | `the_pinned_keys_follow_a_pinned_child_that_moved`, `a_pinned_child_inside_the_region_is_not_among_the_pinned_keys` |
| §6, the kept key | `a_kept_key_is_built_and_kept_by_the_region_alone`, `a_kept_child_whose_item_moved_after_the_layout_stays` |
| §3, a source that shrank after the layout | `a_key_past_a_count_that_shrank_after_the_layout_is_not_asked_for` |
| §6, a release | `releasing_the_last_hold_lays_its_host_out_and_the_child_leaves`, `a_release_that_leaves_its_holder_holding_marks_nothing`, `a_host_watches_from_its_mount_and_not_from_a_service` |
| §6, many releases | `many_releases_between_two_services_mark_each_host_once`: a page of 200 holders unmounts under two lazy hosts, each host's handle is marked once, and a release after the next service pass began marks again |
| §9, the other failure paths | the existing `element::lazy_children::tests` |
| The second target | `a_settled_lazy_pass_allocates_nothing`, with three leases held, one pinned child and a demand that holds declined keys as cases |

`releasing_the_last_hold_lays_its_host_out_and_the_child_leaves` parks a held child outside the
region, drops the lease, and pumps one frame. It scrolls nothing, resizes nothing and marks
nothing itself, and asserts that the child's element and its render child are gone. Without the
mark of §6 that frame lays nothing out and the child is still attached.

By a test of flui-testing, `children_of_a_lazy_host_are_in_key_order`: three residents mounted
at keys 2, 0 and 1 are read back as 0, 1, 2. Under a sort by tree slot they come back in the
order of their ids.

By the harness of flui-objects, for the render objects alone:

- **How it reads a demand.** A test plays the host: `run.update::<R>(id, |object|
  object.demand_mut().take(&mut keys))`, through one helper of
  `crates/flui-objects/tests/harness/`. Each of the six objects has the public inherent method
  `demand_mut`, which its `LazyRender` implementation in flui-view forwards to (§3). A caller
  that takes a demand stands where the host stands. `take` answers `None` when no pass
  committed since the last call, which is the drain the tests below rely on, and a region is
  compared with `IndexBand::new(first..end)`.
- **The helper names its object.** It takes the object's `RenderId` and its type, so a test of
  two slivers in one viewport reads each demand by its id. The helpers of `main` drop the id of
  the sliver a request came from (`harness/tree_sliver.rs:391-393`,
  `harness/varied_extent.rs:244-246`), which one buffer for a whole tree allows and a demand
  per object does not.
- **The sites that take the owner's buffers on `main`,** each moved to the helper:
  `render_object_harness.rs:11756`; `harness_snapshot.rs:131-140`; `harness/tree_sliver.rs:391`;
  `harness/varied_extent.rs:244`, `:952` and `:963`; `harness/sliver_geometry.rs:1619` and
  `:1625`. Each of the four that read requests sorts them already, and two also drop repeats.
  `take` answers keys sorted, without repeats and inside the region. The snapshot of
  `harness_snapshot.rs` is the one expectation that can differ: it changes only where it holds
  one index twice.
- **`sliver_band_steady_scroll_allocates_zero_heap`** (`render_object_harness.rs:21033-21075`)
  loses its lead sliver, which warms the arena's band vector (`:21047-21055`), and its two
  drains per step (`:21067-21068`): no vector is left to warm, and nothing accumulates between
  passes.
- **A window that fills over services.** `a_lazy_object_lays_out_every_resident_while_keys_are_owed`,
  a contract over the rows of the lazy objects: a window that lacks 1,500 children wants
  1,500. The harness, which plays the host, mounts `MAX_BUILT_PER_SERVICE` of them, and the
  next pass lays out every one of the thousand, wants the other 500, and reads as not settled
  in the placement of the two lists and the grid that have one. Four objects bound their own
  window below the cap, so the contract takes a smaller one of them and mounts two thirds: the
  carousel (256 items it shows), the wheel (those in sight) and the two walks over authored extents (a thousand rows). A
  walk that stopped at an absent key would leave residents behind it without a layout.
- **The shown run.** `a_lazy_object_states_the_run_its_viewport_shows`, a contract over the
  same rows: under a viewport with a cache extent on both sides, the region each object
  commits shows the keys inside the paint extent and not those of the cache extent.
- **The grid's window.** The two `const` assertions of §2 item 7, and the existing rows of the
  grid with a count that means "none", unchanged: 1,000 children built by one service.
- **The two-axis viewport,** whose rows are the first tests of the cell forms through a render
  object: `harness_two_axis_viewport_builds_only_the_visible_region`,
  `harness_two_axis_viewport_builds_the_same_region_scrolling_either_way`,
  `harness_two_axis_viewport_keeps_a_pinned_cell` and
  `harness_two_axis_viewport_cost_does_not_grow_with_its_extent`. The last lays out 2,000 by 20
  cells and 20,000 by 200 in one viewport, each with a pinned row and column and scrolled to its
  end, and asserts that the keys the two take and the children the two lay out are equal in
  number. flui-objects has no host, so it counts no build and holds no baseline file.

By tests of the two-axis host in flui-view (`crates/flui-view/tests/two_axis_host.rs`), for the
two rows that need a map and a lease:
`harness_two_axis_viewport_swaps_children_moved_onto_each_other`, and
`harness_two_axis_viewport_removes_a_released_keep_alive_child`, which has the steps of
`releasing_the_last_hold_lays_its_host_out_and_the_child_leaves` over a cell and fails as that
test does when no layout is scheduled. It then hit tests the place the cell had and reads no
child there. The same file holds a sparse table,
`a_table_whose_first_thousand_cells_are_empty_fills`: a window of 1,600 cells whose first 1,200
are empty holds its 400 children after one service, and comes to rest after the next.

By the suites whose expectations do not change, since a list keeps its behaviour: the rows of
`family_sliver_lists`, `harness_lazy_slivers_keep_a_pinned_child_out_of_band`,
`a_pinned_row_stays_announced_until_its_pin_is_released`,
`a_row_keeps_its_state_when_rows_are_inserted_above_it`,
`a_stuck_header_keeps_its_state_when_a_row_is_inserted_above_it` and
`evicting_keyed_residents_copies_no_key`. The expectations that do move are the two of §4 that
read a tree slot, the snapshot above if it holds a repeat, and any suite that mounts more than
1,000 lazy children in one service; the pull request of the first change says why for each.

By a test of flui-widgets through `flui_testing::scenario::Tester`:
`a_window_past_the_cap_fills_with_every_resident_laid_out`. A shrink-wrapped grid of 2,500 tiles
is full after three services of one frame; one of 7,000 shows 6,000 in its first frame and all
in its second. It counts the builds of each service, at most 1,000, and reads the draw list of
each frame: every tile built before the frame's last pass is drawn in it, so no tile a frame
has painted is missing from a later one.

By perf scenarios under `flui_testing::perf::Baselines`:

- `lazy_list_settled_pass` in `crates/flui-view/tests/perf.rs`, added with 0 allocations and 0
  reallocations;
- `list_10k_scroll_warm`, whose file is lowered to the count the change measures, at most the
  bar of "Targets";
- `two_axis_scroll_to_end_small` and `two_axis_scroll_to_end_large` in
  `crates/flui-widgets/tests/perf.rs`, 2,000 by 20 cells and 20,000 by 200, held together by
  `Baselines::hold_scaling` with the cells built and the children laid out as their work
  counters, so the large table must do and cost what the small one does;
- `two_axis_window_fill` in the same file, one table mounted into a window of 12,800 cells,
  held by `Baselines::hold_measured`: the scenario that decides between the scan of
  `resident_slot` and a second buffer ("What each change builds").

By the preflight's search for removed names, which finds none of `request_child_build`,
`emit_retain_band`, `take_pending_child_requests`, `take_pending_retain_bands`,
`SparseChildren`, `set_pinned_indices`, `kept_outside_band`, `sliver_slot_for_child`,
`stamp_sliver_slot`, `hosts_sparse_children`, `enclosing_sparse_child`, `relocate_sparse_child`,
`forget_sparse_child`, `holds_resident`, `FindIndexByKey`, `LazyIndexLookup`, `LogicalSlotMap`,
`watch_pins` or `pin_watchers` in `crates/`, `docs/` or an `ARCHITECTURE.md`, outside the
sections this record supersedes, whose text stays. `find_index_by_key` stays, as the name of the
builder methods (§5), and so does `UNBOUNDED_SENTINEL_WINDOW`, the grid's own window (§2 item 7).

§7 has no program: that `flui_rendering::virtualization` names no key is the import direction
of ADR-0081 §5, which a reader holds. §10 has none before the family moves: its confirmation is
the compile-fail cases of ADR-0521 for the kinds.

## Pros and cons of the options

### 1. A typed position key as an associated type

- Good, because a list's key is a `usize` in every signature it passes through, and the
  compiler writes the index form.
- Good, because the key type is fixed by the render contract: a host cannot build a cell for
  an object that asked by index.
- Good, because one host, one map, one reconcile, one lease and one pin serve both families.
- Bad, because the host's map and the demand are generic, so each exists once per key type in
  a binary that links both families.
- Bad, because every lazy object changes with the entries it calls.

### 2. A second request seam for boxes

- Good, because no sliver file changes.
- Bad, because the reconcile, the eviction, the lease, the pin, the failure containment and the
  swap are written twice, and the next fix reaches one of them. That is "a rule written twice
  so the copies disagree".
- Bad, because the box seam would still need a key type of its own, so it saves none of §1.

### 3. One `usize` for every lazy object

Compose asks for every lazy child by an `Int` (`LazyLayoutMeasureScope.kt:50`, `:67`).

- Good, because nothing in the request path, the host or the element changes.
- Good, because a table whose two counts are known and whose product fits a `usize` is served
  at once: 20,000 rows by 200 columns is four million.
- Bad, because the product must fit. On a 64-bit target that takes two axes near 2^32, which no
  table has. On wasm32, which FLUI builds for, it is 2^32 cells: a sheet of a million rows by
  16,384 columns does not fit.
- Bad, because an axis without a known count has no `columns` to multiply by, and a change of
  the column count changes the key of every cell, where a `CellIndex` changes for the cells at
  and after an inserted column.
- Bad, because a band of the mapped index is whole rows: one band from the first visible cell
  to the last keeps every column of every row between them, and a region that is a product of
  runs becomes a list of bands, one per row.

### 4. A lazy column of lazy rows

- Good, because it needs no new type: each row is a list.
- Bad, because a horizontal scroll lays out every visible row's list, each with its own demand,
  host, map and service. The cost of a pass grows with the visible rows times the fixed cost
  of a host.
- Bad, because a pinned column, a cell that keeps its state across a row move and a hit order
  across rows have no owner: each row knows only itself.

### 5. An erased key

Flutter's `ChildVicinity` is an object hashed on each lookup
(`two_dimensional_viewport.dart:1835`, `:1870`); Compose's item key is `Any`
(`LazyLayoutItemProvider.kt:77`).

- Good, because the transport has one type for every key.
- Bad, because a list pays a boxed key or a hash for each child it asks for, which the first
  driver forbids.
- Bad, because a key of the wrong type for its host is found by a failed downcast at run time.

### 6. The item's identity as the name

SwiftUI gives an application nothing else (`ForEach`); Compose keys its content by the item
key and keeps the index for layout; TanStack keys its measurements by it.

- Good, because state follows an item across any move with no callback from the application.
- Bad, because a layout computes positions: it knows it lacks row 40, not which item row 40
  shows. Every request would go through a table from position to identity, which is the
  builder's own knowledge and exists only for the items already built.
- Bad, because an identity is a value the application supplies, so it is hashed, and its
  equality and hash are user code inside the request path.
- Neutral, because the part of it that works is kept: the view key moves state among the
  children a pass builds (§5).

### 7. A type parameter on the layout context and the pipeline's sinks

- Good, because the request stays a call on the context, as on `main`.
- Bad, because the layout context, both erased contexts, the walk's arena and the pipeline
  owner gain a parameter or an erased sink per key type, for every render object, lazy or not.

### 8. An ordinal the render object mints

- Good, because the sinks, the host's map, `SliverSlot` and the tree slot stay `usize`, and no
  file of flui-rendering or of the element tree changes.
- Good, because no product of two counts is formed, so it has none of option 3's limits.
- Bad, because the table from a cell to its ordinal is a second map of which child sits where,
  in the render object, beside the host's. The host evicts between passes and says nothing
  back, so the object learns of an eviction by scanning its children at the next layout. Two
  maps that disagree in that window are what Flutter's #138977 records.
- Bad, because an ordinal freed by one cell and minted again for another names the old child in
  the host until the host's next service: an identity that is reused, which wants a generation.
- Bad, because the builder and `find_key` speak in cells, so the host translates an ordinal to
  a cell before every build and a cell to an ordinal after every lookup, by a checkout of the
  render object or by a copy of its table.
- Bad, because the order of ordinals is the order they were minted in, not reading order, and
  the kept cells are no band of ordinals: the region becomes a set the host walks.

### 9. The render object owns its demand

- Good, because the demand has one owner and the pipeline, the contexts and `dyn ChildManager`
  name no key.
- Good, because the buffers live as long as the object, so a pass allocates nothing once they
  have grown.
- Good, because the host reads a typed value through the typed access it already uses for the
  item count and the pins (`update_render_object::<R>`).
- Good, because `want` is a push into a buffer the pass borrows: a key costs no dynamic call,
  where a request through the erased context costs one each (`context/layout.rs:516-518`).
- Bad, because a pass borrows a field of the object while the object lays out its children.
- Bad, because a demand no host serves stays in the object, and a checkout that fails needs the
  answer of §2 item 8, where a request in the pipeline depends on no checkout.

### 10. The sinks carry the key behind `dyn Any`

- Good, because the request stays a call on the context.
- Bad, because each pass boxes its keys or pushes into a buffer found by a downcast, and a
  mismatch of key types is a run-time failure.
- Bad, because the two sinks and their two drains stay.

### 11. The sinks carry a key encoded into words

- Good, because the sinks stay plain buffers.
- Bad, because a `usize` pair for every list request doubles what the transport moves, and
  the encoding is a convention each key type and each reader must share.
- Bad, because a region does not encode into the two words of a band.

### 12. A region and, apart from it, the keys wanted

- Good, because it states what `main` computes: an authored-extent walk keeps the residents of
  rows that take no room and asks for none of the absent ones.
- Good, because the region is tested in constant time and never walked.
- Bad, because a pass states two things, which §2 binds into one commit.

### 13. The region alone

Masonry's virtual scroll states a target range and its widget adds every index in it
(`virtual_scroll.rs:196`, `:422`).

- Good, because a pass states one thing.
- Bad, because the host would build every absent key of the region: ten million rows of zero
  extent in a band are ten million builds, where `main` builds none of them.
- Bad, because the host would have to walk the region to find what is absent.

### 14. A sorted buffer

- Good, because a lookup is a binary search with no hash, a reconcile and a building service
  reuse a kept buffer, and an ordered walk is a slice.
- Bad, because a write is a pass over the whole buffer: a building service copies every
  resident to add one.

### 15. A `BTreeMap`

- Good, because an insertion in the middle is logarithmic.
- Bad, because a reconcile into a fresh map allocates its nodes on every rebuild, and a map of
  tens of entries pays for a tree it does not need.

### 16. A hash map

- Good, because a lookup is constant time at any size.
- Bad, because it hashes a key per lookup, has no order for the builds and the render
  children, and its order of iteration is not the order of the keys.

### 17. A sealed key trait

- Good, because every comparison in the request path is framework code, and `LazySlot` can
  name every key.
- Good, because removing the seal later breaks no caller.
- Bad, because a package cannot bring a lazy object with a key of its own.

### 18. An open key trait

- Good, because a package can define its own lazy layout and its key.
- Bad, because `Ord` and `Debug` of the key become user code that runs while the host is
  borrowed, each needing an answer for a panic and for re-entry.
- Bad, because the slot a host hands down can no longer be an enum of the keys.

### 19. One enum of the positions

- Good, because the slot is typed, three words, and written to parent data by a `match` the
  compiler checks against the set of keys.
- Good, because the enum is closed with the sealed set of keys and matched in its own crate
  alone, so no reader holds a wildcard arm that would let a new key pass unhandled (§4).
- Good, because the order of a host's render children is the enum's `Ord`, with no downcast to
  one parent-data type.
- Bad, because `flui-rendering` names every key type in one enum.

### 20. Two erased words and a function that writes them

- Good, because a new key type touches no shared enum.
- Bad, because each key type needs an encoding into two words with laws no compiler checks,
  and each host carries a function pointer to decode it.

### 21. A lazy child's tree slot names nothing

- Good, because the position has one source, the host's map, and every reader is handed it or
  asks the host, for a list and a table alike.
- Good, because `ElementNode` keeps a one-word slot for every element of the tree.
- Bad, because every reader of §4's table changes, and two expectations with them.
- Bad, because the observer's events, which are defined below `flui-rendering`, report 0, and
  so does `ElementNode::slot()` to a reader that ordered a host's children by it.

### 22. The tree slot stays the position, a mirror the host writes

- Good, because the readers, the observer's events and the two expectations stay as they are
  for a list.
- Bad, because a `CellIndex` has no `usize` to write there. A table's readers would take the
  position from the host and a list's from the tree slot: two forms of one rule, and the next
  reader copies the one that is wrong for half the hosts.
- Bad, because a slot wide enough for a cell is three words more on every element, lazy or not.
- Bad, because it is a copy to refresh on every move, the one `main` writes in
  `relocate_sparse_child` (`render_children.rs:457-466`).

### 23. The host answers by child, and hands the value down inside a service

- Good, because no element holds a copy, which is the rule ADR-0494 accepted for every place:
  a move has nothing to refresh, and a reader cannot find a copy that is stale.
- Good, because the semantic mapping moves beside the builder in the manager, and the
  behaviour's second copy of it goes (`sliver_adaptor.rs:955-962`).
- Good, because the walk for a place stays as long as it is on `main` and asks nobody: an
  update that only looks for a `ParentDataView` pays for no position.
- Bad, because a question is a scan of the host's residents, and it is asked for every render
  object created under a resident.
- Bad, because the rule "no question inside a service" is held by a `BUG:` at run time and by
  the list of readers in §4, not by a type.

### 24. A copy on each element down to the first render element

The form ADR-0494 removed (`CoreState::sliver_slot`).

- Good, because a creation reads its position from its own element, in constant time, inside
  a service or outside one.
- Bad, because ADR-0494 removed it: "an element keeps no copy", for the reason that a copy on
  every element between a host and a render object is refreshed by every mount, move and graft
  of the subtree, by a walk that has missed cases before.
- Bad, because it is a third record of the position beside the map and the parent data.

### 25. A copy of the mapping in the host's behaviour, asked by tree slot

- Good, because it is what `main` has, and it needs no borrow of the manager.
- Bad, because it answers from the tree slot, which option 21 takes away, and a `CellIndex` has
  no tree slot to answer from.
- Bad, because the mapping is held twice, by the behaviour and by the delegate the manager
  holds, kept equal by the update that writes both.

### 26. The host builds at most a stated number of children in one service

- Good, because the cap counts what costs: a build. A key the builder declines and a key that
  is resident spend none of it, so a window whose first thousand keys are empty fills behind
  them in the service that hears the thousand answers.
- Good, because no walk is cut. A pass lays out every resident, as on `main`, and no match on
  `ChildLayout` in flui-objects changes: the three answers keep their meaning.
- Good, because the host knows what it left. A service that stopped at the cap holds the keys
  it did not reach and answers `Worked` for them, so progress needs no sign from the pass.
- Good, because the order of builds is the host's to choose: the keys the viewport shows come
  before those of the cache extent.
- Bad, because a pass is no longer bounded by the cap, so the demand needs a bound of its own
  (`MAX_ABSENT_KEYS`), and a window whose absent keys pass it is served short (§9).
- Bad, because a demand of more keys than the cap is walked by every service until it is
  built: the keys given back are named again by the pass that follows.
- Bad, because the region gains the statement of what is shown, two words on a band and four
  on a cell region, which each object has to state.

### 27. A pass wants at most a stated number of keys

The cap counts the keys a pass names, and `want` answers `ChildLayout::Deferred` past it, where
the walk stops.

- Good, because the demand's buffer is bounded by the cap, with no second constant.
- Good, because a service is bounded by what it is handed and counts nothing.
- Bad, because a key the builder declines spends the cap. A table whose window holds 1,600
  cells, the first 1,200 of them empty, names its first thousand, hears a thousand refusals
  and builds nothing. If that service answers `Settled`, cells 1,201 to 1,600 are asked for by
  nobody until the user scrolls. If it answers `Worked`, the next pass names the same thousand
  and the host is served every frame.
- Bad, because the host cannot tell a cut pass from a whole one: the demand of both is a
  thousand keys. The sign and its rule of progress would be a second piece of state beside the
  demand.
- Bad, because a walk that stops leaves the residents past the stop without a layout in that
  pass, children already painted among them, which `main` never does.
- Bad, because `ChildLayout` gains an answer, and each match on it in flui-objects gains an
  arm with a rule of its own.
- Bad, because an ordinary first frame passes it: 1,296 cells of 80 by 20 pixels fill a
  screen of 1920 by 1080.

### 28. No bound

- Good, because it is what `main` has, and a window is full after the one service that
  follows its pass.
- Bad, because one service builds the whole of a window, and its time is the application's
  to set: the grid's own measurement is 160,000 tiles in about 10 s, in one frame
  (`sliver_grid.rs:87-89`).
- Bad, because the queue is bounded for one object only, the grid's guard against a count
  that means "none" (`sliver_grid.rs:75-109`), which the next lazy object has to copy.

### 29. The object remembers a declined key in a record its layout reads

- Good, because `want` answers for a declined key during layout, where no host can be asked,
  from the value the object already holds: its count for a list, its demand for any other.
- Good, because a list keeps the one record it has. A declined key clamps its count
  (ADR-0053 item 3), and its demand holds no declined key at all.
- Good, because a key is forgotten by one owner at one time: the update that replaces the
  builder, the key lookup or the count.
- Bad, because the declined keys of a table are a third buffer of its demand, bounded by
  `MAX_ABSENT_KEYS` and kept sorted by every `decline`.
- Bad, because `want` gains a search of that buffer: a cursor for a walk that ascends, a
  binary search for any other.

### 30. The host remembers a declined key beside its map

- Good, because the answer of a builder stays with whoever called it.
- Bad, because a layout cannot ask its host: a render object reaches no element, which lives a
  crate above it, and the host runs between passes. So the object would name a declined key
  in every pass, and the host would search its record for each key it is handed.
- Bad, because a pass that names keys nobody will build cannot say it is at rest. The service
  would have to tell "every key I was handed is one I hold as declined" from news, which is
  the progress rule of option 27 again.
- Bad, because a mirror the layout can read is a second copy, refreshed by every service and
  dropped by every update.

### 31. Nobody remembers a declined key

Flutter's two-axis viewport: `buildOrObtainChildFor` calls the delegate for every vicinity with
no child, and `_buildChild` returns on `null` with nothing recorded
(`two_dimensional_viewport.dart:1481-1498`, `:338-344`).

- Good, because no record exists to forget, so a builder that starts to answer for a key is
  heard by the next layout with no update between.
- Bad, because the builder runs for every empty key of the window in every layout: a sparse
  table pays for its empty cells on each scroll offset.
- Bad, because a service that hears only refusals cannot be told from one whose refusals are
  news, so either it rests with keys never asked again or it works every frame. Flutter asks
  inside its layout and has no service to answer for; a host that builds between passes does.

## More information

Sources, read at the pins of the header:

- Flutter 3.50.4: `packages/flutter/lib/src/widgets/scroll_delegate.dart` (`SliverChildDelegate`
  `:136`, `findIndexByKey` `:212`, `findChildIndexCallback` `:528`, `TwoDimensionalChildDelegate`
  `:947`); `packages/flutter/lib/src/widgets/sliver.dart` (`SliverMultiBoxAdaptorElement` `:929`,
  `performRebuild` `:969-1057`); `packages/flutter/lib/src/widgets/two_dimensional_viewport.dart`
  (the element's maps `:267-272`, `_startLayout` `:331-334`, `_buildChild` `:338-357`,
  `_reuseChild` `:375-388`, the render object's maps `:785-793`, `_cacheKeepAlives`
  `:1354-1367`, `buildOrObtainChildFor` `:1481-1506`, `ChildVicinity` `:1835-1873`).
- Compose: `LazyLayoutItemProvider.kt` (`getKey` `:77`, `getIndex` `:88`, `findIndexByKey`
  `:94-109`), `LazyLayoutKeyIndexMap.kt:52-95`, `LazyLayoutItemContentFactory.kt:40`,
  `LazyLayoutMeasureScope.kt:50`, `:67`, `LazyLayoutPinnableItem.kt:90-99`.
- Masonry: `masonry/src/widgets/virtual_scroll.rs` (`active_range` `:196`, `items` `:208`,
  `add_child` `:422`, `remove_child` `:449`).
- TanStack Virtual 3.21.0: `packages/virtual-core/src/index.ts` (`getItemKey` `:405`,
  `itemSizeCache` `:540`, `elementsCache` `:715`).

The code of this repository is cited at the head "Context" names.

What this record states from reading and did not measure:

- The transport allocations of a serviced pass on `main`, at least ten and at least six, are
  counted from the code the context table cites, and that the measured frame of
  `list_10k_scroll_warm` serves at least one pass of each kind is read from its test
  (`crates/flui-widgets/tests/perf.rs:407-451`). The perf run of the first change is the
  measurement; if it shows another number of passes, the bar of "Targets" is corrected with it
  and never above the 546 allocations and 34 reallocations its baseline file holds.
- `Option<LazySlot>` is three words on x86-64 with `rustc 1.101.0`, and a band with its shown
  run six. The `const` assertion is what holds the first on wasm32 and on a later toolchain.
- No suite was found that mounts more than 1,000 lazy children in one service, and not every
  suite was read for it. `harness_varied_extent_list_of_zero_extents_builds_a_bounded_window`
  (`crates/flui-objects/tests/harness/varied_extent.rs:827-828`) builds exactly a thousand.
- The readers of a lazy child's tree slot are those a search for `sliver_slot_for_child`,
  `hosts_sparse_children`, `sliver_slot` and `.slot()` finds in `crates/flui-view/src`,
  `crates/flui-testing/src` and the tests of flui-view at that head. A reader in a tool that
  reads the observer's events from outside the workspace was not looked for.
- That no service of a host is on the stack when a position is asked of it (§4) is read from
  the two readers and from `ElementBase::update`, which is given no tree. It was not run.
- The cost of a question to the host, a scan of its residents for each render object created,
  is reasoned and not measured. The two window-fill scenarios of the second change measure
  it; the two scroll-to-end scenarios hold the window still and cannot show it.
- The time of a service, about 30 ms for 1,000 builds, and of the builds between two paints,
  about 0.2 s, are derived from the grid's measurement of 10,001 tiles in about 0.3 s
  (`sliver_grid.rs:87-89`), taken on the widget harness. It was not run again.
- That a window fills behind a thousand declined keys in one service, and that a host whose
  keys are all declined rests after two, is walked through §2 and §3 and not run: no code of
  this record exists. The tests "Confirmation" names for the two are what runs them.
- The external sources were read on 2026-12-15, and Flutter's four files again at the tag of
  3.50.4 on 2026-12-25, where every cited line stands. The others were not read since.

Found on `main` while this record was grounded, and not decided by it:

- The comment at `crates/flui-runtime/Cargo.toml:132-133` gives
  `push_pending_child_request_for_test` as a reason for the `testing` feature of
  flui-rendering. No code at that head has the name.

Revisit when:

- a lazy object needs a key that is not an index or a cell (a path in a tree): a new implementation
  of `LazyKey` and a variant of `LazySlot`, or the end of the seal;
- a table merges cells, so that a cell is kept for a row or a column outside the runs:
  `CellRegion` gains the form that names it;
- a table's builder yields cells that are no members of its grid: `LazySlot::Cell` gains a
  semantic position (§4);
- an observer needs a lazy child's position in `ElementMounted`: the event gains a field of a
  type flui-foundation can name;
- a measurement shows the scan of a host's residents for a child's position, in the second
  change or after it: the map gains a second buffer sorted by child;
- a tree holds so many lazy hosts that one layout of each per released lease shows in a frame:
  the table then needs to know the host of a holder, which it resolves through the tree today;
- a window of more than 6,000 children must be full in its first frame, or a service of 1,000
  builds proves too long for a frame on a device: `MAX_BUILT_PER_SERVICE`, or the six passes
  of ADR-0308, is what moves;
- a window holds more than a million empty keys: the declined keys take a form that names runs
  of them;
- the lazy slivers move to the form of ADR-0521: `Rows` is given the run its viewport shows
  (§10);
- a sort of a measured list is shown to re-measure more than its band: that is the case an
  extent cache keyed by item identity serves and a splice does not;
- the kinds of ADR-0521 §3 change before the slivers move: §10 is restated over the kinds that
  record then has.
