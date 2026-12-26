# ADR-0052: Lazy sliver child identity, relocation, and per-item recovery

- **Status:** Accepted (2026-09-03)
- **Date:** 2026-09-03
- **Superseded-by:** [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §3, §4 and §5, for items 1 and
  2 (the index-keyed map and a relocation that writes the tree slot) only; the reconcile stands.
- **Revised:** 2026-12-23 (§2 and §5: a lazy child's render object is created by its first build and not
  by its mount, [ADR-0494](ADR-0494-an-element-s-first-build-creates-its-render-object-configured-in-full.md);
  an element without a render id is a normal state)
- **Related:** [ADR-0050](ADR-0050-global-key-identity-and-frame-reservations.md) (GlobalKey identity and the duplicate verdict), [ADR-0051](ADR-0051-anchor-stationary-scroll-correction.md), [ADR-0003](ADR-0003-virtualization-core-and-reentrant-build.md), [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md); issue #530

*A lazy sliver's resident children are reconciled against a changed data
source in two phases into a fresh map — every keyed resident is matched by
key wherever it now sits, relocated in place when its index moved, and
re-stamped — so keyed insert, remove, and reorder keep element state without
a callback for moves inside the built band, and with `find_index_by_key` for
moves out of it. A per-item wrapper carries the item's key salted, never as
its `GlobalKey`. A panicking item builder yields a render-owning error box at
exactly that index. A `GlobalKey` graft out of the list makes the list forget
the child.*

## Context

Flutter's `SliverMultiBoxAdaptorElement.performRebuild` (`widgets/sliver.dart`)
rebuilds every resident index when the delegate changes. It first remaps
keyed residents through `delegate.findIndexByKey`, writes the remapped
children into a *second* map (`newChildren`), then processes each index with
`updateChild`. Two properties of that shape are load-bearing: the second map
(an in-place remap of one index-keyed map overwrites a resident on any shift
of two or more), and the key match happening only through the callback (a
`SliverChildListDelegate` derives one; a builder delegate without
`findChildIndexCallback` loses state on reorder).

Flutter restores each item's key outside the per-item `RepaintBoundary` with
a `KeyedSubtree` carrying a `_SaltedValueKey` (`widgets/scroll_delegate.dart`).
FLUI's wrapper must own the render node the sliver reads, so it carries the
key itself; forwarding the raw key made the wrapper and the item both
register a `GlobalKey` — a debug panic at mount, a duplicate report in
release — so no lazy item could carry a `GlobalKey` at all.

`SliverChildBuilderDelegate.build` wraps `builder(context, index)` in its own
try/catch and substitutes `ErrorWidget.builder(details)`, a `RenderErrorBox`.
FLUI's item builder was called bare, and `ErrorView`'s element owned no render
node — as a lazy child it would have been a phantom index the sliver never
laid out.

## Decision

1. **Two-phase keyed reconcile into a fresh map** (`SparseChildren::reconcile`).
   Snapshot every resident `(index, element, key)`; build every resident index
   inside the band the layout pass retained (a keyless resident outside it is
   carried over untouched for the band eviction that follows — never rebuilt,
   never mounted fresh out of band) plus every keyed resident's index and, for
   each keyed resident, the index `find_index_by_key` reports; match
   each built view to the first unclaimed resident with an equal key wherever
   it sat (first wins on duplicate local keys, as the dense reconciler does),
   or positionally for keyless views of the same type; apply into a fresh map —
   update in place, relocate first when the index changed, mount the unclaimed
   views, evict the unclaimed residents. **Improvement over Flutter:** a keyed
   move *within* the built band needs no callback; `find_index_by_key` only
   widens the set of indices to build (Flutter's callback is the only way it
   matches at all). A move out of the band without the callback loses state,
   as in Flutter; that limit is documented on the API.
2. **Relocation is one tree operation** (`ElementTree::relocate_sparse_child`):
   the slot is written first, then the render descendants are re-stamped in
   place. A render object created later inside a moved item reads the slot from
   the tree (`ElementTree::render_place`), so it takes the new index. The band
   walk's uniqueness `debug_assert!` guards the invariant.
3. **The wrapper's key is salted** (`SaltedKey`): equal only to another salt of
   an equal item key, hashed apart, never `is_global_key`. A delegate's
   `find_index_by_key` sees the item's own key through `SaltedKey::unsalt`.
4. **Per-item recovery** (`build_item_or_report`): every builder call (for a
   requested index, for a reconciled index, and the `find_index_by_key`
   callback) runs contained; a panic yields the registered error
   view for that index only, unkeyed (so it can never claim a user's keyed
   item), updating in place while the panic persists. A list inside an error
   view gets none: the panic goes on and the error view leaves (ADR-0494).
   `ErrorView` is a render
   view over `RenderErrorBox`, which fills a bounded axis and takes a finite
   fallback row on an unbounded one (Flutter's `100000 × 100000` would swallow
   a scroll extent), paints the message in debug builds only, and reports it to
   diagnostics in every build.
5. **The boundary covers the item's mount and update, not just its builder.**
   `build_item_or_report` sees only the call that produces the *view*; the
   panics an item can still throw are in its own `View::create_element`, which
   `ElementTree::insert` calls, and in the hooks its update and its builds run
   (`create_render_object` and `update_render_object` among them, ADR-0494).
   Both call sites in `SparseChildren` bound the mount and the update, the
   build pass bounds a build (`replace_failed_resident`), and all of them
   substitute the same error view at the same index.

   What the failure left in the tree is the insert's to take out again
   (`ElementTree::withdraw_insert`), so its caller has nothing to undo, and it
   differs by how the child got there (`InsertedChild`). A **minted** node, the
   ordinary fresh mount, is in the slab and parented but announced nowhere:
   `insert` emits the `Mount` event and tells the observer as its last step,
   and never writes the parent's `child_ids` at all. `discard_unannounced`
   retires it: a
   `remove_finalized` with the unmount observation suppressed, since
   announcing the removal of a node no observer saw mount would break
   ADR-0040's causal ordering. A **retaken** one differs in every respect: the
   retake relocates a live element and runs its own `update` (user
   `update_render_object` with it), so the panic site sits *after* a committed
   relocation, the element was already announced as a reparent, and it carries
   a subtree — it goes out through an ordinary `remove_subtree(.., Finalize)`.
   That mode finalizes the root as well as the descendants, so a broken keyed
   element cannot wait in the inactive queue to be retaken again. A failed
   **update** of a resident leaves a live, half-configured render object that
   `apply_render_update_impact` never marked dirty, so the resident is removed
   outright rather than kept: a silently stale subtree is the one outcome
   worse than a visible error.

   **Improvement over Flutter.** Flutter calls `createRenderObject` and
   `updateRenderObject` bare (`framework.dart` `RenderObjectElement.mount` /
   `updateRenderObject`); the nearest catch is `BuildOwner.buildScope`'s, at
   *dirty-element* granularity, which abandons the whole host's rebuild,
   reports, and substitutes nothing — so a single bad item takes its
   neighbours with it, while a bad *builder* one line away is recovered per
   item by `_createErrorWidget`. FLUI gives both stages the same per-item
   containment. A panic from the insertion of the created object into the render
   tree (a `BUG:` path, the object's own `attach`, or the wake of the host the
   insertion sends) is contained with `create_render_object`: the insertion takes
   the node out again before the panic leaves it.

6. **A losing list forgets a grafted child** (`ChildManager::forget_child`,
   driven from the active `GlobalKey` retake): its bookkeeping drops the
   element so a later band eviction or delegate refresh never reaches into the
   new parent's subtree. Flutter's `forgetChild`.

## Consequences

- Keyed insert/remove/reorder on `ListView::builder` / `GridView::builder`
  preserve `ViewState`; `GlobalKey`'d items mount under the per-item boundary;
  a panicking item renders a visible error row and its neighbours are intact —
  whether it panicked in its builder, its `create_render_object`, or its
  `update_render_object`.
- `RenderErrorBox` joins the render-object catalog (harness-tested).
  `ErrorElement` and `ElementKind::Error` are gone: an error view is an
  ordinary render element. A render element mounted without a `PipelineOwner`
  (a render-less unit-test tree) treats `update` as a no-op, and so does one
  that has not been built yet, whose first build creates the render object from
  the view it holds then. A render id without an owner is a `BUG:` panic.
- **Recorded divergences.** `_replaceMovedChildren` (Flutter: `SliverList`
  only) is effectively always on: a moved keyed resident's old index is rebuilt
  because every keyed resident's index is; the extra build is evicted by the
  next band at worst. **Improvement over Flutter:** `performRebuild` rebuilds
  every resident and `collectGarbage` drops the out-of-band ones afterwards;
  FLUI reconciles before it evicts (so a keyed item can move with the viewport
  and keep its state) and therefore skips the keyless residents the band is
  about to drop — a scroll that rebuilds the host costs no builder call for an
  item it does not keep. The `_didUnderflow` look-ahead one past the last key is covered
  structurally: the adaptor's render update forces a layout, and the band walk
  re-requests the next index inside the same frame's fixpoint. `updateChild`'s
  layout-offset preservation across a render swap is covered by the walk
  rewriting every in-band offset from the virtualizer each pass.
- **Keyed descendants of removed subtrees are deactivated, not unmounted**
  (issue #838). `remove_subtree` stops its walk at a `GlobalKey`'d descendant
  and routes it through the soft-remove path, so another parent can retake it
  before finalization, as Flutter does; a retaken element keeps its own
  children. This is tree-wide: `id_reconcile::remove_child` delegates to
  `remove_subtree`, so there is one implementation. It matters here because
  the per-item `RepaintBoundary` is an unkeyed wrapper, so without it a lazy
  item could not be grafted to another list with its state. Permanent teardown
  (`detach_root_widget`) has no frame after it, so it must not deactivate;
  `SubtreeRemoval` makes the two cases explicit at the call site.

## Alternatives considered

- **In-place single-map remap.** Rejected: any shift or swap of two
  keyed residents orphans one element (still attached, stamped, unevictable)
  and trips the band walk's uniqueness assertion.
- **Band-local key matching only, before building.** Rejected: it needs the
  built views to match against; it is phase two of the design, not a
  pre-step.
- **Forwarding the raw item key on the boundary.** Rejected: the `GlobalKey`
  double registration above.
- **An index-keyed error view.** Rejected: `key_eq` to a user's
  `ValueKey<usize>` lets `find_index_by_key` move the error element onto the
  user's item.
