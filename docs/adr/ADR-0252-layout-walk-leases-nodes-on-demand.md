# ADR-0252: The layout walk leases nodes on demand, so its cost follows the work

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-21
- **Amends:** the render-tree storage entry of `crates/flui-rendering/ARCHITECTURE.md`
  ("Render-tree storage uses a `Slab<RenderNode>`")
- **Revised:** 2026-11-03 — §1: the slab owns the generations and retires a slot whose
  generations are exhausted, instead of panicking after the slot was already freed; removal and
  `clear` take nodes out before any destructor runs, so a panicking one cannot leave a stale id
  resolving or the owner's bookkeeping undone
- **Revised:** 2026-12-28: §1 and §2: the slots stand in pages, so a tree grows without a copy of its
  nodes, a lease reads them through a shared borrow in place of a base pointer, and an id is
  checked against the occupant's generation in the slot's header
- **Superseded-by:** [ADR-0565](ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)
  for item 1 of the decision only, its `GenSlots` ledger and the generation the ledger and the
  header hold, with the lines of "Slots and lease" that repeat them and the generation check
  item 3 names: the ledger is a `SealedGenSlots` that holds a slot's count and retires the slot
  at `Count::LAST`, the header holds the occupant's count, 0 while it has none, and an id
  resolves while the header equals the count its word carries under the ledger's seal. The rest
  of the item stands

## Context

`layout_dirty_root` prepares a walk before any `perform_layout` runs:

1. `collect_subtree_ids` visits every descendant of the dirty root and hashes it into a `HashSet`;
2. `get_subtree_mut` resolves each id, builds a `HashMap` of wanted slots, then iterates the
   **whole slab** (`collect_disjoint_mut`), so it also pays for nodes outside the subtree;
3. `SubtreeArena::new` builds a third map, `RenderId -> (NodePtr, AtomicBool)`.

A scroll frame that marks one viewport (a relayout boundary) therefore costs O(subtree) plus
O(slab) and three allocations, although the walk stops at the first cache hit under every item.
A single dirty leaf under the window's root boundary touches the whole tree. Relayout boundaries
and the layout cache bound the *work*; the preparation does not follow that bound.

The earlier attempt to acquire lazily stopped on a real constraint: `slab::Slab` offers no raw
per-slot pointer, and `Slab::get_mut(&mut self)` while another node's `&mut` is live is undefined
behaviour (Miri). Pruning the pre-collection at clean relayout boundaries is unsound too, since a
parent can hand a clean boundary new constraints.

## Decision

1. **Own the slot storage.** `RenderTree` keeps nodes in a `NodeSlab`: a `PagedVec` of slots, each
   `{ occupant: Option<Generation>, in_flight: Cell<bool>, parent: Cell<Option<RenderId>>,
   index_in_parent: Cell<u16>, state: UnsafeCell<SlotState> }` with
   `enum SlotState { Vacant { next_free: Option<u32> }, Occupied(RenderNode), Retired }`, and a
   `GenSlots` ledger parallel to the slots (ADR-0313). The
   header fields sit outside the `UnsafeCell`, so they are readable while a node's `&mut` is live. The
   parent link lives only in the header: `RenderTree::parent` reads it, `set_parent_link` and
   `insert_*_child` write it, and neither `RenderNode` nor `NodeLinks` keeps a copy, so the two
   cannot disagree. Code that holds only a node (the layout walk) asks the lease.

   The slab mints every `RenderId` and empties every slot. The ledger holds a slot's generation:
   its occupant's, or, while the slot is vacant, the one its next id will carry. A slot at
   `Generation::LAST` has no next step: its removal makes it `Retired`, which holds no node and
   never returns to the free list, and the ledger keeps `LAST` for it, so no id is ever issued
   twice. The header names the generation of the occupant and is empty without one, so an id
   resolves exactly while its slot's `occupant` is the id's generation: one comparison beside the
   node, which refuses the last occupant's id of a retired slot too.

   Inserting and removing go through `&mut NodeSlab` only, never during a lease. `remove` commits
   in this order, and nothing after the first write can fail: (a) check that the slot is
   `Occupied` and peek the ledger's step; (b) take out the render object and the parent data
   (`RemovedNode`), leaving `Vacant { next_free: head }` or `Retired`; (c) clear the header and,
   when the step exists, commit it and link the free-list head; (d) the caller drops what (b) took after its own
   bookkeeping. `RenderTree::take_subtree` takes a whole subtree out this way, children first,
   and `PipelineOwner::remove_render_object` drops what it took only after it has cleared the root
   and invalidated the former parent; `clear` resets the root and takes every node out before the
   first drop. A `Drop` that panics therefore runs against a removal that is already complete,
   with every old id stale, and a caller that catches the panic sees a consistent tree and owner.
   `insert` pops the free list. A vacant or retired slot owns no `RenderNode`, so nothing is
   double-dropped and no `MaybeUninit` exists. A stale id fails the header check before
   the state is read, and that check is all a lease needs; `acquire` checks `Occupied` as a second
   guard. The `slab` dependency leaves `flui-rendering`.

2. **One lease per walk.** `RenderTree::lease(&mut self) -> TreeLease<'_>` holds the exclusive borrow
   of the tree for the walk and lends the slots out of it as shared: a header is `Cell`s beside the
   occupant, which nothing writes meanwhile, and a node sits in an `UnsafeCell`, so a `&Slot` made while
   another node's `&mut` is live covers nothing that borrow claims. The Miri objection above was to
   a `&mut Slab`, which nothing forms until the lease drops.

3. **Acquire along edges.** `TreeLease::acquire(parent, child) -> Result<NodeGuard, RenderError>`:
   resolves `child` with the existing generation check (O(1)), rejects an id whose header
   `parent` is not `parent` (`NodeNotFound`, as an id outside the subtree is today), sets the
   slot's `in_flight` bit or returns `LayoutCycle`, and yields the `&mut RenderNode` for exactly the
   guard's life. Every read `acquire` makes is of slot headers, never of a `RenderNode`: it is
   called from `layout_child` while the parent's guard exposes `&mut RenderNode` to
   `perform_layout`, so an edge check that read the parent's child list would alias that borrow.
   The header is the non-aliased side storage for exactly this reason, and it is the invariant the
   arena's side map provides today, without the map. A child that left the parent's list during
   the walk is not possible: structure changes through `&mut RenderTree`, which the lease holds.

4. **`SubtreeArena` becomes a thin walker over the lease.** Its sinks (`laid_out`, failures,
   poison retries, child requests) stay as they are; `by_id` goes, and
   `from_tree` takes the lease. The walk reads no test-only seed: the render-object harness
   installs its parent data on the node at mount, as a view writes it
   (`PipelineOwner::update_parent_data`).

5. **Dead code goes.** `SubtreeArena::new(ids, refs)`, its id map and the per-walk seed copy are
   deleted, and so are `RenderTree::get_subtree_mut` and the query walks' up-front collection: the
   dry intrinsic, layout and baseline queries (`query.rs`) enter nodes through the same lease
   (`QueryWalk`), so they cost the nodes they visit. `collect_subtree_ids` stays for
   `remove_recursive`.

## Diagram

```
 before                                   after
 ------                                   -----
 dirty root R                             dirty root R
   |                                        |
   v  O(subtree) + O(slab)                  v  O(1)
 collect ids -> HashSet                   lease(&mut tree)  -- slots lent as shared
 resolve ids -> HashMap                     |
 iterate whole slab                         v  per layout_child(parent, child)
 build by_id HashMap                      acquire: resolve gen  -> edge check
   |                                         -> in_flight bit   -> &mut node
   v                                         |
 walk (stops at cache hits)               walk (stops at cache hits)  O(nodes reached)
```

## Consequences and verification

- Layout preparation is O(nodes the walk reaches), with no allocation proportional to the subtree.
  `PipelineCounters` gains `nodes_acquired`, so the claim is a counter, not a stopwatch.
- Tests (in `crates/flui-rendering/tests/`, one module of `main.rs`):
  `a_scroll_frame_acquires_only_the_nodes_it_lays_out` (a 10k-item list, one viewport mark:
  `nodes_acquired` equals laid-out plus cache-hit roots, not the item count), re-entry of an
  ancestor still reports `LayoutCycle`, an id outside the walked subtree still reports
  `NodeNotFound`, remove-then-insert churn reuses a slot under a new generation without leaking or
  double-dropping a node, a panicking `perform_layout` leaves no `in_flight` bit set, and the
  existing poison and degradation tests run unchanged. The failure paths of §1 are pinned in
  `dispose_eviction`: `an_exhausted_render_slot_retires_and_its_last_id_never_resolves_again`,
  `a_clear_whose_destructor_panics_leaves_every_old_id_stale` and
  `a_destructor_that_panics_during_removal_still_commits_the_owner`; the Miri unit test
  `lease_resolves_no_id_of_a_retired_slot` checks that a lease claims nothing for a retired slot. The `pipeline::owner` Miri sweep covers the new
  `unsafe`, which stays in the one sanctioned file.
- `layout/scroll_10k` joins the frame benches.
- Out of scope: pruning the walk itself; the layout cache already does that.

## Alternatives rejected

- **Prune the pre-collection at clean relayout boundaries.** Unsound: a parent can hand a clean
  boundary new constraints, and the boundary must then lay out.
- **Keep `Slab` and cache the arena between frames.** The cache would need invalidation on every
  structural change, which is the bug class this walk exists to avoid.
- **A per-node atomic flag inside `RenderNode`.** Reading it while the node's `&mut` is live up
  the stack is the aliasing read the side bit exists to avoid.

## Slots and lease

```
 RenderTree
 +-- NodeSlab: PagedVec<Slot>   lent as shared by lease()      id = (index, generation)
       slot i: +-------------------------------+-------------------------------------+
               | occupant, in_flight, parent   | state: UnsafeCell<SlotState>        |
               +-------------------------------+-------------------------------------+
                                         Vacant{next_free} | Occupied(RenderNode) | Retired
                  read freely, even       &mut handed out only through
                  while node is leased    EnteredNode, one per slot
 +-- GenSlots ledger, entry i: occupant's | next id's while Vacant | LAST once Retired

 acquire(parent, child):
   1. occupant is the id's generation?  no -> NodeNotFound
   2. in_flight[child] already set? yes -> LayoutCycle   (double acquire refused)
   3. child is a child of parent?   no  -> NodeNotFound  (non-child acquire refused)
   4. set in_flight, return guard; guard drop clears it, also on unwind
```

## Safety obligations

`NodeSlab` is a module of `flui-rendering`, not a crate. Every `unsafe` block carries a `SAFETY:`
comment naming the lease invariant it relies on: the tree is exclusively borrowed for the lease,
no slot is emptied while a lease lives, and at most one live `&mut` per slot, enforced
by `in_flight`. The lease and acquire tests run under the `pipeline::owner` Miri job, including a
double acquire and a non-child acquire, both of which must be refused.

## Follow-up

A persistent layer tree, edited in place across frames, is out of scope here (see ADR-0253).
