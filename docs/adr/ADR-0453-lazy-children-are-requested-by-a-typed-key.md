# ADR-0453: Lazy children are requested by a typed key

- **Status:** Proposed (2026-12-15)
- **Date:** 2026-12-15
- **Related:** [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md) (§1's offset index
  stands; §2 and §3 state the request and the eviction by index, and "What acceptance changes in
  accepted records" quotes the clauses this record would change),
  [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) §8 (the build between two layout
  passes that serves a demand),
  [ADR-0052](ADR-0052-lazy-sliver-child-identity-and-recovery.md) (the keyed reconcile into a
  fresh map, which §5 states over a key),
  [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md) (one lifecycle for
  every lazy sliver, whose contract §3 splits),
  [ADR-0056](ADR-0056-keep-alive-is-an-element-side-lease.md) (a keep-alive lease names its
  holder, not a position),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (the pinned set §6 keys),
  [ADR-0308](ADR-0308-layout-build-fixpoint-charges-only-passes-without-progress.md) (the bound
  of the passes a demand may cost),
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a demand is committed
  before the builder runs),
  [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md) (code that names no
  view type is compiled once, which §3 and §4 keep),
  [ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md)
  (a structural edit reaches the offset index as a splice),
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (the perf scenarios that hold the costs)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3), `androidx/androidx@a6cc50a3`,
  `linebender/xilem@1b91b693` and `TanStack/virtual@24c225db` (3.21.0), each cited inline with
  its path and lines; Flutter issues
  [#141101](https://github.com/flutter/flutter/issues/141101),
  [#138977](https://github.com/flutter/flutter/issues/138977) and
  [#158982](https://github.com/flutter/flutter/issues/158982), and SwiftUI's
  [`ForEach`](https://developer.apple.com/documentation/swiftui/foreach), read on 2026-12-15

## Context and problem statement

A lazy render object builds only the children near the viewport. During layout it names the
children it lacks and the children it keeps, the element that hosts them builds and evicts between
two layout passes (ADR-0017 §8), and layout runs again. On `main` every name in that exchange is a
`usize`: the index of a child in a list. A viewport that scrolls a table along two axes names a
child by its row and its column, and a `RenderBox` has no entry to ask for a child at all. Paths
below are this repository's at `9f2727c09`.

| Fact | Evidence |
|---|---|
| A lazy sliver asks for a child by `usize` and states the band it keeps as two `usize`, through two entries the sliver layout context alone has | `crates/flui-rendering/src/context/layout.rs:600-605` (`request_child_build`), `:648-650` (`emit_retain_band`), inside the sliver-only block `:504-651` |
| The two entries feed two sinks typed by `usize`, copied from the layout walk's arena to the pipeline owner and from there to the build owner | `crates/flui-rendering/src/protocol/sliver_protocol.rs:1096`, `:1105`; `crates/flui-rendering/src/pipeline/owner/subtree_arena.rs:287`, `:296`; `crates/flui-rendering/src/pipeline/owner/layout.rs:716`, `:723`; `crates/flui-rendering/src/pipeline/owner.rs:420`, `:431` |
| The sinks are drained by different rules: a pass that only evicts takes the bands and leaves the requests, and a request that later meets no band is served with the band `(0, usize::MAX)` | `crates/flui-view/src/owner/build_owner/child_requests.rs:151-152`, `:234` |
| A serviced pass allocates its transport: the two arena sinks start empty on every walk, the owner's buffers are taken whole, and the build owner groups them into two hash tables, a vector per sliver, a list of ids and a list of managers, with one hash per request | `subtree_arena.rs:414-415`; `owner.rs:488-490`, `:501-503`; `child_requests.rs:179-186`, `:192-198`, `:204` |
| The host's contract with the build owner names children by index: `service(&[usize], retain_first, retain_last, …)`, `holds_resident(logical_index, child)`, `replace_resident(logical_index, …)` | `crates/flui-view/src/element/child_manager.rs:100`, `:117`, `:121` |
| The map from position to child is `BTreeMap<usize, ElementId>`; a reconcile fills four vectors and a fresh map | `crates/flui-view/src/element/sparse_children.rs:51-53`, `:355`, `:378`, `:406`, `:433`, `:461`, `:536` |
| A child's index is written in five places: the map's key, the element's slot in the tree, the `sliver_slot` of the child and of every component under it, the render child's parent data, and a table each lazy object rebuilds every pass | `sparse_children.rs:651-658`; `crates/flui-view/src/tree/element_tree/render_children.rs:468-483`; `crates/flui-view/src/element/generic.rs:98-103`; `crates/flui-view/src/tree/element_tree/mounting.rs:400-419`; `crates/flui-rendering/src/parent_data/sliver_variants.rs:60-81`; `crates/flui-objects/src/sliver/logical_slot_map.rs`, rebuilt at `crates/flui-objects/src/sliver/virtualized_band.rs:796-800` |
| The pinned set is built by the host as a `BTreeSet<usize>` on every service and cloned into each of six render objects | `crates/flui-view/src/element/sliver_adaptor.rs:862-895`, `:155-158`; `crates/flui-objects/src/sliver/pinned.rs:38-52` |
| One index outside the band, a list's stuck header, is a field of the render object that the host reads back | `sliver_adaptor.rs:175-177`, `:897-905`; `crates/flui-objects/src/sliver/sliver_list.rs:137`, `sliver_varied_extent_list.rs:160`, `band_parts.rs:58` |
| A keep-alive lease names the element that holds it and no index; the host finds the child it sits in on each pass | `crates/flui-view/src/owner/keep_alive.rs:75`; `render_children.rs:105-118` |
| State follows a keyed item to a new position through a callback from a view key to an index, and the builder takes an index | `sliver_adaptor.rs:85`, `:88` |
| The render contract fixes the protocol and the parent data: `RenderSliver<Arity = Variable, ParentData = SliverMultiBoxAdaptorParentData>`; six objects implement it, and the body of `service` is compiled for each | `sliver_adaptor.rs:105-107`, `:716-828`, `:1297`, `:1637`, `:1749`, `:1849`; `sliver_tree.rs:49`; `sliver_varied_extent_list.rs:37` (both in `crates/flui-view/src/element/`) |
| The children a pass keeps are more than the children it asks for: a walk over authored extents keeps the residents of rows that take no room and asks for none of the absent ones | `virtualized_band.rs:547-580` |
| The offset index is keyed by a dense index and takes a structural edit as a splice | `crates/flui-rendering/src/virtualization.rs:309`, `:448` |

What other frameworks record for the same work:

| Source | What it shows | Answer here |
|---|---|---|
| Flutter keeps one map from index to element and allocates a second one, and a hash map of extents, on every rebuild; the render object keeps its own map of kept-alive children | `packages/flutter/lib/src/widgets/sliver.dart:965`, `:975-976`; `packages/flutter/lib/src/rendering/sliver_multi_box_adaptor.dart:232` | one map with one owner, rebuilt into a buffer it keeps (§3) |
| Flutter's two-axis viewport keys five maps by `ChildVicinity`, a heap object hashed on every lookup; a layout allocates two of them | `packages/flutter/lib/src/widgets/two_dimensional_viewport.dart:267-272`, `:331-334`, `:785-793`, `:1835`, `:1870` | a `Copy` key compared in a sorted buffer, no hash (§1, §3) |
| [#141101](https://github.com/flutter/flutter/issues/141101): two keyed children that trade vicinities failed an assertion, since moving one overwrote the map entry of the other | the issue, closed 2024-01-26; `two_dimensional_viewport.dart:375-388` | the reconcile fills a fresh map, so neither entry is overwritten (§5) |
| [#138977](https://github.com/flutter/flutter/issues/138977): a kept-alive cell was not removed when its hold ended, and a later query read a child without geometry; the render object's bucket and the element's map disagreed | the issue; `two_dimensional_viewport.dart:793`, `:1354-1367` | the lease lives beside the one map, and a released child leaves in the pass that sees the release (§3, §6) |
| [#158982](https://github.com/flutter/flutter/issues/158982): keyed items of a list lose their state when their index changes unless the application supplies `findChildIndexCallback`; the two-axis delegate has no such callback | `packages/flutter/lib/src/widgets/scroll_delegate.dart:203-212`, `:528`, `:947-965` | one `find_key` for every key type (§5) |
| Compose asks for every lazy child by one `Int` and identifies its content by a boxed `Any` key, hashed; a pinned item holds its key and a last known index | `compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/lazy/layout/LazyLayoutMeasureScope.kt:50`, `:67`; `LazyLayoutItemProvider.kt:77-109`; `LazyLayoutKeyIndexMap.kt:52-95`; `LazyLayoutPinnableItem.kt:90-99` | options 3 and 6 |
| Masonry's virtual scroll states one contiguous range of `usize` and holds a `BTreeMap<usize, _>` of children; one axis, no item identity | `masonry/src/widgets/virtual_scroll.rs:196`, `:208`, `:422`, `:449` | the rejected form of §2 |
| TanStack Virtual keys its measurement cache by an item key, one hash lookup per row | `packages/virtual-core/src/index.ts:405`, `:540`, `:715` | the rejected form of §7 |
| SwiftUI gives the application item identity alone (`Identifiable`, or an `id` argument) and no position | `ForEach` | option 6 |

The question: by what does a lazy render object name the child it asks for and the children it
keeps, so that a list keeps its index at no cost, a two-axis viewport names a cell, and each
piece of state in the exchange has one owner?

## Decision drivers

- **A list pays nothing for the second key type.** The index form compiles to what `main` has or
  to less: no boxed key, no hash of a key, no dynamic call per child.
- **One owner for each piece of state.** `main` writes a child's index in five places and drains
  two halves of one statement by different rules ("Recurring defects": state spread over several
  records, a copy that misses its source).
- **The layout context and the pipeline name no key type.** A type parameter there reaches every
  render object's layout entry and every erased context, for one feature of two families.
- **A key's order and equality are framework code.** The request path sorts and searches keys
  while a host is borrowed; user code there would need an unwinding and re-entrancy answer at
  every comparison.
- **State follows the item, not the position.** An insertion above a row moves its position.
  Its state, its keep-alive hold and its pin stay with it.
- **Every queue and map is bounded** by something the frame controls, and a pass that cannot be
  served says so with a typed answer.
- **A settled pass allocates nothing.** The request path is on the frame path of every scroll.
- **Code is not compiled once per render type where it names none** (ADR-0405's argument, applied
  to the six lazy objects).
- **The offset index stays a leaf** (ADR-0003 §1): `flui_rendering::virtualization` names no
  child, no element and no key.

## Considered options

For the name of a lazy child:

1. A typed position key: an associated type of the render contract, `usize` for a list and
   `Vicinity` for a table.
2. A second request seam for boxes, beside the sliver one, with its own element and map.
3. One `usize` for every lazy object: a table maps a cell onto `row * columns + column`.
4. No two-axis key: a lazy column of lazy rows.
5. An erased key: a boxed or hashed value the pipeline carries without knowing its type.
6. The item's identity as the name: the layout asks for an item key and positions are derived.
7. A type parameter on the layout context and the pipeline's sinks.

For the transport of a demand:

8. The render object owns its demand, and the pipeline carries only which hosts stated one.
9. The pipeline's sinks carry the key behind `dyn Any`.
10. The pipeline's sinks carry a key encoded into a fixed number of words.

For the shape of a demand:

11. A region to keep and, apart from it, the keys wanted.
12. The region alone: every key in it that is absent is wanted.

For the host's map:

13. A sorted buffer searched by comparison.
14. A `BTreeMap`.
15. A hash map.

For who may be a key:

16. A sealed trait.
17. An open trait an application or a package implements.

For the position an element carries down to its render child:

18. A closed enum of the stamps.
19. Two erased words and a function that writes them.
