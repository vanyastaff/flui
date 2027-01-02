# flui-view Architecture

Per-crate ledger for architecture decisions that span more than one module in
this crate. Partial: this file exists for the `## Mapping
decisions` entries below; a full crate architecture writeup is deferred.

---

## Element taxonomy

Every element is one `Element<V, A, B>`: the View type `V` (`Clone + 'static`),
an arity marker `A: ElementArity`, and an `ElementBehavior` `B` that supplies the
view-specific build/lifecycle half. `ElementCore<V, A>` carries the common logic
(mount/unmount/activate/deactivate, view storage and update, `PipelineOwner`
propagation, dirty tracking). `ElementArity` is a marker subtrait of
`flui_foundation::Arity`; it carries no associated child storage (the
slab-resident `ElementTree` is the single element graph).

The behavior families, each at one arity:

| Behavior | Arity | Notes |
|---|---|---|
| `StatelessBehavior` | `Single` | `view.build()`; publishes what `provide` writes |
| `ProxyBehavior` | `Single` | `view.child()` pass-through |
| `StatefulBehavior<V>` | `Single` | owns `V::State`, `init_state`/`dispose`; publishes what the state's `provide` writes |
| `InheritedBehavior<V>` | `Single` | publishes the view itself, which it shares with the core |
| `AnimatedBehavior<V>` | `Single` | composes `StatefulBehavior<V>` |
| `ParentDataBehavior` | `Single` | proxy-shaped parent-data tag |
| `RenderBehavior<V>` | `Variable` | owns the render object |
| `StatefulRenderBehavior<V>` | `Variable` | owns `V::State` and the render object the view creates; the state configures the object, publishes and builds its child, its children (`RenderViewState::children`) or none (ADR-0322 §4) |

An element's code is compiled once per view type, so only what names `V` stays generic
(ADR-0405). `CoreState`, the core's view-independent state, is what the build, update, hook and
render-custody helpers take, with the view's `TypeId` as a value. The steps of a component's
build (`element/component_build.rs`) and of a render object's creation, update and unmount
(`element/render_custody.rs`) are one body each, which takes the author's hooks as a trait object
over the borrowed view and state. The half that runs after a hook
panicked (panic records, `ErrorView` substitution) is an `#[inline(never)]` `#[cold]` function
reached only when `FirstPanic::is_held` says so, since a function the optimizer inlines is
copied into every view type again.

`Leaf` and `Optional` are render-object arity (`flui_foundation::Arity`), not
element arity: no element instantiates them. The type aliases in `element/mod.rs`
name the concrete tuples:

```rust
pub type StatelessElement<V> = Element<V, Single, StatelessBehavior>;
pub type ProxyElement<V>     = Element<V, Single, ProxyBehavior>;
pub type StatefulElement<V>  = Element<V, Single, StatefulBehavior<V>>;
pub type InheritedElement<V> = Element<V, Single, InheritedBehavior<V>>;
pub type AnimatedElement<V>  = Element<V, Single, AnimatedBehavior<V>>;
pub type RenderElement<V>    = Element<V, Variable, RenderBehavior<V>>;
pub type StatefulRenderElement<V> = Element<V, Variable, StatefulRenderBehavior<V>>;
```

The reconciler stores each element as an `ElementKind` two-word wrapper around
`Box<dyn ElementBase>`, gated at construction on the seven behavior-family
sub-traits (`StatelessElementBase`, `StatefulElementBase`, `ProxyElementBase`,
`InheritedElementBase`, `NotificationElementBase`, `RenderElementBase`,
`RootElementBase`). `ElementKind::element` and `element_mut` dereference
`&dyn ElementBase` directly with no enum discriminant word (`Option<ElementKind>`
stays 16 bytes via the box pointer niche), so mount, update and unmount go
through that one trait object.

---

## Mapping decisions

### Lazy collection declarations are independent of resident slots

The generic adaptor installs `SemanticSetMapping::declared_set` through the
required `LazyMultiBoxRender::set_semantic_set` at creation and replacement; a mapping that is
`SemanticSetMapping::none` declares none, and the sliver then has no node of its own.
The mapping retains separator membership and composed offsets; an Unknown
declaration does not become a known accessibility total after a layout probe.
A resident's position (`SliverSlot`, in a `LazySlot`) carries its logical and semantic index only. The three concrete producers
are list, fixed-extent list and grid. ADR-0227 records the rendering and native
consumer contract; its widget acceptance rows consume actual delivered packets.

### Lazy residents participate in the owned child graph

A lazy host lists none of its residents in `child_ids`, and each holds tree slot 0: its position is
the key the host holds it at (`ElementBase::lazy_slot_of`). Lifecycle retirement,
activation, deactivation and ancestry repair snapshot those residents through
their registered child manager as well as dense children. Manager guards end
before lifecycle delivery. Terminal retirement preflights the complete owned
graph before withdrawing lazy residency, then visits descendants before
removing their host render object. It does not enqueue still-active lazy
children for a second teardown after their render objects have disappeared.

`lazy_children::tests`,
`lazy_children::reconcile_tests` and `element_tree::tests` cover
retake, recovery and identity refusal.

### A lazy host keeps the keys of the region and the children a lease holds

A lazy host's children are its `LazyChildren<K>`: a list of residents ordered by key, which is an
index for a list. A service keeps built those whose key the region of the render object's demand
holds, a list's stuck header among them (`IndexBand::keeping`), and those a keep-alive lease holds
([ADR-0056](../../docs/adr/ADR-0056-keep-alive-is-an-element-side-lease.md), the focused row of
ADR-0265 among them). It resolves the leases when it starts, which the reconcile reads, and again
for the eviction after it, since the updates between them may take or release one. A kept keyless
resident is reconciled like one in the band, so a stuck header shows its data as it changes, and a
view built for the kept index is mounted in that service when it replaces the resident's. The
region comes from the last layout, which may have run before or after the data moved, so a service
that reconciled a list with a stuck header evicts nothing and leaves that to the one after the next
layout. A child the reconcile moved to another key stays longer, until a `Build` service that builds nothing:
the region of a list comes from extents kept by key, and the rows put in above the child are measured
only once they are built. A build
outside the region is admitted for no key. Pinned in this crate by
`the_kept_index_is_rebuilt_not_carried_over`,
`the_kept_index_is_mounted_outside_the_band`,
`a_kept_child_whose_item_moved_after_the_layout_stays` and
`the_eviction_spares_a_child_held_during_the_reconcile`
(`lazy_children::reconcile_tests`), and in `flui-widgets` by
`a_stuck_header_outside_the_band_rebuilds_when_its_data_changes`,
`a_stuck_header_whose_view_type_changes_is_replaced_in_one_pass`,
`a_stuck_header_keeps_its_state_when_a_row_is_inserted_above_it`,
`a_sticky_header_that_is_no_longer_current_is_released` and
`a_hold_taken_in_an_update_keeps_a_row_the_band_leaves`.

### Missing inherited providers remain ancestry dependencies

A `depend_on` lookup that returns `None` still depends on the element's ancestry
([ADR-0187](../../docs/adr/ADR-0187-missing-inherited-dependencies.md)). The reactive graph's
ledger holds a miss as an edge of the element whose source is `ABSENT`, on the element's list
alone, so no mark reaches it; a change of the types an element above publishes wakes it.
Deactivation ends every lookup of the element, found or not, and its element keeps a flag that
its activation takes; permanent teardown drops both (ADR-0549 §1).
Lifecycle misses persist like lifecycle masks. Successful builds replace their
missing reads; contained failures preserve the previously accepted ones and add
new reads. `get` keeps its existing non-subscribing lookup contract.

`missing_inherited_reads_refresh_lifecycle_and_survive_build_recovery` exercises
both public context paths, repeated activation and failure before a previous read.
Mounted widget cases `reparenting_an_unscoped_hero_adopts_its_first_route` and
`reparenting_refreshes_a_build_time_miss_but_prunes_an_unread_one` verify first-scope
adoption, preserved state, new child geometry and removal of an unread dependency.

### Element-depth authority

`ElementDepth` can be minted only by this crate, while element implementations
receive the opaque depth when the tree stamps it. `trybuild_ui::ui_tests` pins
E0624 for depth minting and E0308 for raw-integer stamping, alongside an
opaque-depth forwarding caller.

Element-local state is a `Signal<T>` created with `ctx.signal(value)` in
`StatefulView::create_state`, so the state field is the handle itself;
"Writes open through a WriterSource" and "Signal mutation is commit-on-unwind,
not transactional" state its write admission and panic containment.
A value worked out from others is `ctx.computed(..)`, the selection of one key among many
`ctx.selected_key(..)` (ADR-0640).

### Clean widget frames report no builds

The binding's draw-frame entry clears build telemetry even when no build work is pending.
Dirty frames reset the same report through `BuildOwner::build_scope`; lazy child service
adds its builds to that frame's report. A realm pump producing no draw frame retains the
most recent actual frame report. Clearing telemetry does not route build work or change
the scheduler's drain budget. Pinned by
`tests/build_owner.rs::clean_binding_frames_report_no_builds`.

### A child the parent hands back unchanged is not built again

ADR-0245. `BoxedView` shares its erased view (`Rc<dyn View>`), and the allocation is the
view's identity. `View::create_element` takes the view as `Rc<Self>`, so the element keeps
its configuration in that allocation (`ElementCore::shared_view`) instead of a copy, and
`dispatch_view_update` takes the allocation each update offers (a view offered by reference
alone is copied into one). An update offering the shared view the element already holds
returns `ViewUpdate::Unchanged` before replacing or marking dirty: no `did_update_view`, no
render-object update, no rebuild. The element holds the allocation, so another view cannot
take its address. Boxing a `BoxedView` returns it
unchanged; `Child` and `Children` lend their `BoxedView`s, not the views inside, so the
reconciler sees the identity. The child accessors (`ProxyView::child`, `InheritedView::child`,
`ParentDataView::child`) and `RenderView::visit_child_views` hand on the `&BoxedView` the view
holds, `ChildViews` holds `BoxedView`s, and `ElementTree::insert` and `mount_root*` mount from
one, so an element is never created from a copy of a view a parent holds shared; a `ViewSeq`
tuple, array or `Vec` of a concrete type erases each child into a `BoxedView` of its own clone
as it is visited. A parent that rebuilds for its own reasons (a focus edge, a
route change) therefore rebuilds what it builds and hands the child it was given back
as it is. Anything the child reads reaches it by its own schedule (state, an inherited
value, a signal); a `build` reading something else no longer refreshes when an ancestor
rebuilds. The identity check runs ahead of `should_skip_rebuild`, which compares
equal-but-distinct views: the view derives write it from the type's `PartialEq` when it has one
([ADR-0412](../../docs/adr/ADR-0412-a-derived-view-that-is-partialeq-skips-the-rebuild-of-an-equal-view.md),
`a_derived_view_skips_an_equal_rebuild_by_its_partial_eq`) and else field by field through
`ViewValue`
([ADR-0448](../../docs/adr/ADR-0448-a-derived-view-without-partialeq-compares-field-by-field.md),
`a_derived_view_without_partial_eq_compares_field_by_field`) unless the type is
marked `#[view(always_rebuild)]`, and an element that skips takes the equal view it was offered
(`a_skipped_row_builds_next_from_the_view_it_was_last_offered`); a hand-written
`View` overrides it, and `Memo<V>` wraps a view of a type the caller does not own. A view that is
not compared names why (`View::uncompared`), and `BuildOwner::profile_builds` counts what each view
built and why (`owner/build_owner/build_profile.rs`, ADR-0448 §4,
`a_profile_says_why_each_view_built_and_what_keeps_it_from_being_skipped`). Pinned by
`flui-widgets` `a_child_handed_back_unchanged_is_built_only_when_something_it_reads_changes`
(unchanged, rebuilt anew, unchanged but dependent) and
`the_first_focus_gain_does_not_rebuild_the_app_under_a_drag`.

### Owner and key envelopes retire after authority is withdrawn

**Rule:** the build owner's reactive graph, tree observer and scheduled-build
callback are independent ownership envelopes, and so are the boxed keys held by
the registry, scope, reservation and displacement maps. Healthy
destruction keeps field and container order. After a destructor failure has
propagated, or during an incoming unwind, the remaining envelopes are still
destroyed, each under containment where it can run user code, and the first
failure is the one raised
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)).

**Rule:** key authority is withdrawn before the key is retired. Registration
prepares the local key before claiming scope authority; scope hashing, equality
and cloning run outside the scope borrow. A comparison pins the complete hash
bucket (owner tags and allocation markers) and revalidates it afterwards; one
fresh retry is allowed, and a second mismatch is refused as an unstable
comparison ([ADR-0126](../../docs/adr/ADR-0126-reentrant-scoped-key-comparisons.md)).
A failed local insertion rolls back by cached hash, owner and allocation marker
without calling key hashing or equality. Release removes local and scoped
authority before either key is dropped, so a key destructor may inspect the
scope or claim the key again. A scope snapshot may defer physical key
destruction until its pins retire; logical authority is already gone by then.

**Limits:** competing destructors inside one opaque graph or user value are not
contained, and local registry callbacks and other raw build-owner fields are
outside this boundary.

**Pinned by:** `tests/recovery/owner_key_retirement.rs` and
`tests/recovery/owner_key_lookup_reentry.rs`, `rollback_invokes_no_key_callbacks`,
`scope_clone_read_reentry`, `scope_clone_competing_owner_reentry`,
`local_clone_competing_owner_reentry` and
`key_collision_same_owner_and_stale_release`.

### Suspended build distinguishes fresh admission from queue transport

`BuildPremise` binds a checked admission stamp to the existing external inbox
allocation. Local BuildOwner and ElementOwner scheduling and external batches
advance that stamp before queue dedup and frame wake, including an already
pending element whose state changes. The stamp advances atomically (`AtomicU64`,
lock-free for local scheduling, `premise()`, and `accepts_premise()`), while
external batch queue admission commits under the inbox's pending mutex; no wake
or external iterator runs under that guard. Absorbing, capping, returning or
requeuing already admitted work does not advance it. Closed inboxes refuse
compatibility.

Counter exhaustion makes compatibility permanently false, including a token
compared with the same current untrackable state. It does not refuse subsequent
build work. `exhausted_build_premise_keeps_work_deliverable` seeds only the initial
terminal counter privately, then exercises actual external admission, occupied
queue dedup, transport, local admission and ordered delivery. Public scheduling
cannot reach the terminal counter in a finite test. No per-element allocation,
new owner identity or numeric getter is needed.

### Exhausted owner identities refuse admission permanently

An owner tag is claim authority, so its allocator never wraps or reissues a
retired tag. The final nonzero tag is admitted once; after that, owner
construction panics permanently. Existing scoped claims stay usable, and a
stale release cannot withdraw a later owner's claim.

### A first build goes depth first, past the dirty queue

**Rule:** when `BuildOwner::drain_build_scope` has built an element whose child
list is empty, it mounts the returned views and builds the whole subtree below
them before the next pop (`BuildOwner::build_first_children`,
`owner/build_owner/first_build.rs`). Each child is mounted, built and followed
by its own children before its next sibling mounts. An element with children
keeps the reconcile, and the children it mounts wait in the queue.

**Reason:** the queue exists to order rebuilds of unrelated elements and to
find what a rebuild has to look up: its causes, a pending dependency change,
the providers it read before, its old children. An element that was never built
has none of these, and its parent has just handed over its view. Queued, each
one would cost a heap entry and a table entry on the way in and out, and the room
both grow for the largest mount would stay with the owner.

**Order:** the parent is built before the child, and of two siblings the earlier
is built with its whole subtree first. Below a render element render objects
therefore attach in slot order, and a mount there does not mark the render
parent for the reorder that a reconcile owes. A first build that starts at a
component does mark it: the render parent above may already hold the render
objects of later siblings
(`a_component_that_lost_its_child_mounts_the_next_one_in_its_slot`).

**Limits:** a child that a `GlobalKey` brings in was built before: when dirty
it goes through the queue. The path from the first element to the current one is
a stack of the owner's, not the thread's, so the depth of a tree is not bounded
by the thread's stack. The inbox is absorbed once the subtree is built, so
several children that notify one ancestor cost it one rebuild, and a child that
changes a shared listenable reaches the listeners of every subtree built before
it, each of which is rebuilt once more in this drain
(`children_that_notify_one_ancestor_cost_it_one_rebuild`,
`a_late_sibling_reaches_every_listener_built_before_it`).

**Failure:** a child whose `create_element` panics is never mounted: the error
view mounts in its place and is built there. One whose `create_render_object`
or lifecycle hook panics during its build is replaced by the error view, which
waits in the queue and marks the render parent for a reorder, as everything the
queue replaces does. An application's error view stands inside a component of the
framework (`FailureSubstitute`), so a failure of the error view is known by what
stands above it. When it fails, in its mount
(`an_error_view_that_cannot_be_mounted_leaves_the_parent_queued`), in its build,
in something it builds
(`an_error_view_that_fails_too_leaves_its_place_to_the_child`) or in a later
drain (`an_error_view_that_fails_in_a_later_drain_leaves_its_place_to_the_child`),
the place is left empty, the panic goes on, and the parent waits to mount its
child again: queued for a build, or marked for layout where it is a lazy host.
Any other panic
queues every element of the path that still misses a child, and the one that was
building, and then goes on: the next `build_scope` mounts what is missing and
builds no finished element again
(`a_first_build_that_panics_is_finished_by_the_next_one`). The views no
child was mounted from are dropped after that, each contained, since their
`Drop` is user code
(`a_view_that_panics_when_dropped_loses_neither_the_rebuild_nor_the_first_panic`).

### A failed insert leaves nothing behind

**Rule:** an insert returns a child or leaves nothing of it in the tree,
wherever it panics: in the hooks of the mount, as the `GlobalKey` is registered,
or as a retaken element is activated, updated and given its new place
(`ElementTree::withdraw_insert`). A key it took from an element of another type
goes back to that element, whenever the taker leaves: the registration of a key
remembers the live holders it displaced
(`a_key_goes_back_when_its_taker_fails_to_build`). A render object an element
creates at its first build leaves the render tree again, through
`did_unmount_render_object`, when its place cannot give it its parent data: the
element waits and creates another
(`a_render_object_without_its_parent_data_is_created_again`). A creation that
fails leaves none of the handlers it registered in the interaction lane
(ADR-0494, `a_creation_that_fails_leaves_no_target`), and an update that panics none of those it
registered before (`a_configured_view_leaves_no_target_whether_its_update_fails_or_not`).

A removal always finishes: a destructor of a state, or of a value it published, that panics stops
nothing, and the first such panic goes on once the whole subtree has left
(`ElementTree::remove_subtree`), or everything the frame's last sweep unmounts
(`BuildOwner::finalize_tree`). A keyed child whose render object cannot be
detached, or whose loss wakes a host that panics, waits for that sweep like any
other, and one another parent was taking is unmounted at once
(`a_wake_that_panics_strands_no_keyed_child`). A removal that cleans up after a failure destroys
its own panic instead, so the first failure is the one that is recorded and the
error view still takes the place (`contain_cleanup`).

What leaves the tree is disposed in the removal and destroyed after the frame
([ADR-0541](../../docs/adr/ADR-0541-a-removed-element-is-disposed-in-the-build-and-its-memory-is-freed-after-the-frame.md)):
`dispose`, the unmount hooks, `ElementUnmounted` and the drop of the state come in the build, and the
`ElementNode` with its view waits in `BuildOwner` (a `Retired<ElementNode>`), as its render object does in
`PipelineCell`. `WidgetsBinding::free_retired` destroys them one at a time with the tree not borrowed, the
last to leave first, so a parent lets go of the views it shares with its children before they are destroyed.
What the sweep of the inactive elements unmounts counts as older than what the same frame's build removed
(`RetiredStack::end_pass`), for the same reason. A test that removes elements from a bare `BuildOwner` takes them
with `BuildOwner::take_retired`. Pinned by flui-runtime's
`a_removed_view_is_destroyed_after_the_scene_is_handed_over` and
`a_nested_view_is_destroyed_one_level_at_a_time`.

**Reason:** a child that failed is in no child list, so nothing would ever take
it out: its key would answer for the next mount of the same view, which panics
as a duplicate, and every retry would leave one more element and render object
(`a_child_that_fails_after_it_mounted_leaves_nothing_behind`,
`a_child_that_cannot_join_its_parent_gives_back_the_key_it_took`,
`a_retaken_child_that_fails_under_its_new_parent_leaves_nothing_behind`,
`an_error_view_that_fails_too_leaves_no_element`,
`a_failed_child_that_panics_when_dropped_leaves_its_place_to_the_error_view`,
`a_destructor_that_panics_leaves_nothing_of_its_subtree`,
`a_destructor_that_panics_stops_no_sweep`).

### A pass that stops keeps the children it has

**Rule:** a panic that leaves a pass over a parent's children leaves the parent
with every child the pass placed and every old one it did not come to. A
reconcile keeps the two in lists of its own (`Pass` in `tree/id_reconcile.rs`)
and writes them to the parent on both ways out; a lazy host keeps its residents'
map true at each step that runs code of the application
(`LazyChildren::reconcile`). The next pass matches its views against them.

**Reason:** a child mounted by the pass and listed nowhere is never found again:
its `GlobalKey` makes the retry a duplicate, and a keyless one leaks. A child
listed though it is gone answers for an index nothing stands at
(`a_reconcile_that_stops_keeps_every_child_that_is_left`,
`a_reconcile_that_a_removal_stops_keeps_the_children_around_it`,
`an_eviction_that_panics_leaves_its_index_to_the_item`).

**The work left over** is asked for again. The parent of a reconcile is still
queued. A lazy host owes the refresh of its residents until one ran to its end,
and each sliver whose service did work, or stopped, is laid out again; those the
pass did not reach hold their demands untaken
(`a_refresh_that_stops_is_done_again_by_the_next_frame`). A
subscriber that panics before the first of them is served marks the same slivers
before its panic goes on
(`a_panic_around_the_service_leaves_no_list_without_its_items`), and an
element a panic stops before its build began stays in the queue
(`an_element_whose_build_did_not_start_stays_in_the_queue`).

### A child keeps its slot when a sibling leaves

**Rule:** a `GlobalKey` that takes a child out of a parent's list leaves the
child's slot empty until the parent is built again
(`ElementNode::release_child`). The next reconcile sees the children at the
slots the last build gave them, `None` where one left
(`ElementTree::collect_children_by_slot`), and an empty slot ends its positional scans
as a child of another type does. A child is looked up by its slot, never by its
position in the list (`ElementTree::child_index`).

**Reason:** the new parent may be built before or after the old one. Matched by
position, the children behind the one that left would move up a slot when it left
first, and take over each other's state; matched by slot, both orders give the
same children (`a_donor_matches_its_children_alike_before_and_after_the_move`).
In a parent that is still mounting, a child mounted after the loss stands at its
view's slot, one past its position, and a failure there is replaced at that slot
(`a_child_that_fails_beside_a_child_that_left_leaves_its_place_to_the_error_view`).
The empty slots cost no memory: `ElementNode` keeps the number of slots beside
its depth.

### Same-drain absorption of a mid-drain external schedule

**Rule:** `BuildOwner::drain_build_scope`'s heap loop absorbs the
out-of-frame external inbox (`ExternalBuildScheduler` /
`RebuildHandle::schedule`) at the top of *every* pop, not only once before
the first one. An id landing in the inbox while its own drain is still
running joins that same `build_scope` call: an id with an entry in `dirty_reasons`
merges the new causes into whatever still-live entry holds the id (on the
heap, or sitting in a deferred layout-builder scope bucket); one without an entry gets
it fresh, keyed by the tree's *authoritative* depth (never the depth
captured at `schedule` time), and routes it exactly as any other
newly-dirtied id would be for the current drain target — a Global id landing
during a `LayoutBuilder(scope)` drain defers to the root bucket for the next
Global pass, and the mirror lands a scope-local id in `isolated[scope]`
during a Global drain.

**Reason:** a build that calls another element's `RebuildHandle`
synchronously (a `Listenable` notifying a subscriber it owns, the common
`AnimatedBuilder`/`AnimatedView` shape) lands in the inbox. Emptying the inbox
only once, before the loop starts, would leave a schedule that arrives
mid-loop until the *next* `build_scope` call, a whole extra frame, although
the notifying build and the notified rebuild belong to the same
user-observable action. A `Duration::ZERO` implicit-animation retarget, for
example, snaps the controller's value synchronously in `did_update_view` and
the dependent `AnimatedBuilder`'s listener fires in that same instant, so its
rebuild has to join the same drain.

**Choice:** absorb per pop, bounded by a per-*frame* budget
(`BuildOwner::mid_drain_absorbs_left`, reset to `MAX_MID_DRAIN_ABSORBS = 16`
at every `build_scope` entry). The budget is genuinely per FRAME, not per
`build_scope` CALL: `build_scope` factors into the reset plus
`build_scope_impl`, and every mid-frame re-entrant caller — the
layout-builder fixpoint's own `drain_prepared_build_target` calls, and
`service_child_requests_impl`'s lazy-sliver "second build_scope" pass —
reaches `build_scope_impl` directly instead of `build_scope`, so none of
them re-runs the reset. A RE-ENTRY is an absorb with no entry for an element that already
built in this pass (`LastBuild`, a number in its node): it
already completed a build in this `build_scope` call, so this landing is
some element being notified again after that build, by itself, by a child,
by the other half of an A↔B ping-pong, or by an element built later that
changed what it listens to. The budget charges the second and every later
re-entry of an id (a bit beside that number), never its first and
never a first-time absorb: each of those happens at most once an id, so they
are finite however many elements one notification reaches, and capping them
would paint a frame in which some listeners show the new value and the rest
the old one. On exhaustion, the id is left in the inbox for the
next `build_scope` (the existing `has_dirty_elements` gate already
schedules that frame) and a `tracing::warn!` fires once per streak,
re-arming only after a frame that ends with budget left — there is no
frame-complete hook on `BuildOwner`, so the re-arm check runs retroactively
at the *next* `build_scope` entry.

**Decision 1 (no descendant-only debug assert):** a mid-build schedule is
not asserted to name a descendant of the element currently building.
The inbox is the only route for a listener-driven or cross-thread
rebuild, and a `RebuildHandle::schedule` call carries no structural
guarantee that it targets the building element's subtree (`RebuildHandle` is
`Send + Sync`, callable from a worker thread or from an unrelated element's
build with no relationship to whichever element the drain happens to be
building), so there is no cheap invariant to assert; an assert would either
never fire (too weak to catch anything) or reject a legitimate
cross-subtree listener (too strong).

**Decision 2 (a re-entered element keeps rebuilding):**
FLUI cannot tell "during my own build" from "after it,
before the next pop" apart from a synchronous `schedule` call alone: by the
time the drain gets back around to absorbing the inbox, the building
element's build has already returned and its `dirty_reasons` entry has
already been removed (ordinary post-build cleanup, not something this
change added), so a re-entry, a landing with no entry for an id that already
completed a build in this `build_scope` call, looks identical whether it
is that same element rescheduling itself, a child notifying its
already-built parent, or one half of an A↔B ping-pong. FLUI therefore
rebuilds a re-entered element once per re-entry: the first freely, the later
ones up to `MAX_MID_DRAIN_ABSORBS` a frame. Coalescing them would need
`RebuildHandle`'s inbox entry to also record "was this scheduled during a
build the current drain has not yet reconciled," which is out of scope.

The re-entries are visible in `BuildOwner::last_frame_build_report`:
`elements_built` counts distinct elements,
so a re-entered element counts once there, while `builds_run` counts every
completed build, so it counts once per build. The two differ exactly by the
frame's re-entries, which is why the perf baseline records both
(`children_that_notify_one_ancestor_cost_it_one_rebuild`).

That report starts again at every build pass, so a frame whose focus repair
rebuilds within it (`WidgetsBinding::rebuild_within_frame`) keeps only its
second pass there. `BuildOwner::build_totals` keeps what every pass built since
the owner was made: elements built (each pass's distinct count, summed), builds
run, builds per cause, and the elements the tree mounted and unmounted. The
mount totals are bumped by `ElementTree` where a node enters and leaves its
slab (`mount_root_with_pipeline_owner`, `try_insert_with_provisional_order`,
`remove`, `remove_finalized_inner`), through the `ElementOwner` every one of
them takes, so no element kind counts itself; a node whose mount panicked and
that the tree discarded counts once each way. A harness reads the totals on both
sides of what it measures and takes `BuildTotals::report_since_into`
(`replacing_three_children_with_three_others_mounts_three_and_unmounts_three`,
`a_second_build_pass_keeps_the_first_pass_mounts_in_the_totals`).

**Decision 3 (the wake callback, set by `BuildOwner::set_on_build_scheduled`, fires mid-drain):**
`ExternalBuildScheduler::schedule` fires the wake callback on every
newly-queued id regardless of whether a drain is already running.
**Unasserted:** no test pins this. Latching the frame request while a drain runs is the
alternative not built: the redundant frame request this can cause is discarded downstream
by the ordinary dirty-state gate a wake-with-nothing-new-to-do already hits, so adding the
latch(es) would trade a real per-callsite invariant (every fresh inbox
entry asks for a frame) for a saving with no measured cost — take it up
only if a wake-count oracle ever shows the cost is real.

**Decision 4 (a build pass owes its own wakes):**
An entry the pass schedules through its `ElementOwner` (a provider marking its source,
a child scheduling itself during reconciliation, a lazy
sliver mounting a child) does not run the wake callback where it is
scheduled: `FrameWake::AfterPass` records the wake as owed, and
`drain_prepared_build_target` delivers it once every element is back in the
tree. The hook is the binding's code; run inline, a failing wake unwound
through the update of the element whose change scheduled the entry, and the
per-child containment replaced that healthy subtree with an error view, so
its state was lost. A failed owed wake still reaches the caller and stays
owed for the next request to retry. Pinned by
`a_failing_frame_request_while_a_provider_notifies_keeps_its_subtree`.

**Decision 5 (a frame request made for user code never unwinds into it):**
`RebuildHandle::schedule`, `BuildOwner::schedule_build_for`, the
`BuildAdmission` a signal write admits its mark through, and an entry scheduled outside a
pass all run the wake callback contained: a failing hook is reported
through `tracing` and retained, the entry or the mark stays pending, and the wake stays
owed for the next request to retry. The hook is the binding's failure, not
the caller's: a widget that schedules and then keeps working (a `Focus`
listener that rebuilds and then calls `on_focus_change`, a `SelectionArea`
that reports its committed selection, a snack bar queue that wakes every
scaffold) would otherwise stop halfway through accepted work, and fixing
that widget by widget never ends. Only the pass's own owed wake (Decision 4)
still reaches its caller, the binding. Pinned by
`a_failing_frame_request_still_delivers_every_focus_edge`,
`a_panicking_wake_still_reports_the_committed_selection` and
`a_failing_wake_during_an_update_is_reported_not_unwound`.

**Decision 6 (what a disposal schedules is built in its frame):**
An element under a global key that leaves the tree waits in the inactive list
and is disposed when the pass finalizes, after the elements that replace it
have mounted. A disposal that hands work to an element that stays (an
`Overlay` passing its handle to the overlay that mounted over the same handle
beside it) schedules a rebuild then. `BuildOwner::finalize_tree_and_build_what_waits`
builds what the external inbox holds after the frame's finalization, once, and
finalizes what that build removed, so the frame does not show the gap. The
inbox cannot tell who queued an entry, so the build also takes what a
listener or another thread queued after the frame's drain, a frame early. It
continues the frame's report and re-entry budget (`build_scope_impl`, not
`build_scope`): an element capped earlier in the frame (Decision 2) is capped
again, and what the build's own disposals schedule waits for the next frame.
A window with a layout builder or a lazy host unmounts after its layout
instead, since a child they build there may claim an element that the frame's
build let go: `settle_layout_with_builders` runs its passes, unmounts once,
builds what the disposals scheduled and lays that out, once too. The verdict
on the frame's `GlobalKey` declarations is then its last step's,
`service_child_requests`. The build
runs inside the runtime's `Finalize` segment phase where no layout may claim
anything, so a panic
it raises is reported in that phase. Flutter unmounts the inactive elements
under `lockState` and asserts on a `markNeedsBuild` there
(`flutter/flutter@3.50.3`, `packages/flutter/lib/src/widgets/framework.dart:3362`
and `:5392`), so a hand-over at disposal cannot be written at all. Pinned by
`a_rebuild_a_disposal_schedules_is_built_in_the_same_frame`.

### A first build creates the render object at its place

**Rule:** the first build of a render element creates its render object, configured in full, and
inserts it into the render tree under the nearest render object above the element. Nothing above
takes part: there is no element-side child-mutation seam (insert / move / remove / attach / detach
of a child render object on the parent element), and an element keeps no copy of where it stands in
the render tree.

**The live paths, family by family:**

- *Insert*: the first build (`render_custody::create`, shared by `RenderBehavior` and
  `StatefulRenderBehavior`) runs `create_render_object` with the tree borrowed, so inherited data
  resolves in it, and asks the tree for the place (`ElementTree::render_place`): the nearest
  element above that owns a render object, and, where that is a lazy host, the direct child of the
  host on the way, whose position the host answers. A parent is always built before its children, so the walk is as
  long as the run of composite elements between the two. `PipelineOwner::insert_child_render_object`
  then writes both link directions, with no layout or paint queue entry of the node's
  own, since the work marked on its parent reaches it.
- *Remove*: `render_custody::unmount` → `PipelineCell::release_render_object`
  (the unmount hook, then the dispose cascade), with keyed soft-remove relocation tokens for
  children that are merely leaving view rather than dying. A reconcile
  runs the removals of its dense children in one removal batch for the
  parent's render object (`PipelineCell::with_batched_removals`): each
  removed subtree leaves the render tree at once, its id left in that
  render object's child list until the batch ends and compacts the
  list once, so dropping `k` of `n` children costs `O(n + k)`, not
  `O(k·n)`.
  `ElementTree::reorder_render_children_after_build` settles only dirty
  render parents' direct frontiers into slot order in top-down depth order
  after a build.
- *Move*: a GlobalKey reparent carries the render-relocation tokens
  (`PipelineOwner::detach_render_subtrees` / `attach_render_subtrees`,
  carried through the inactive-element record) and takes the render object below the nearest one
  above the new parent, which the same walk answers.

**The gate:** a render object whose element has a parent but no render object above it is reported
by `render_custody::create` and refused by a debug build
(`crates/flui-view/tests/orphaned_render_mount.rs`).

### Lifecycle capability types are nameable through the facade

`BuildContext` returns async and post-frame handles whose canonical public paths
are also exported by `flui-view`, and therefore by `flui::view`. This includes
`TaskToken`, `BoxedTask`, local scheduling errors, and the timing value types
used by post-frame callbacks, including the cross-platform `Instant`. Widget
authors can store explicitly typed capabilities acquired in `create_state` or `init_state` without
adding scheduler dependencies. These are reexports of the existing types, not
new wrappers or duplicated scheduler state: task-token cancellation and weak
post-frame ownership keep their existing contracts.

The external facade-extension fixture acquires the handles from a live binding,
polls a task to completion, cancels a pending task, and executes local and shared
post-frame callbacks using named timing types. It runs with both `flui` and a
renamed dependency. Scheduler construction and local lane implementation remain
outside this view-level capability vocabulary.

The facade's `flui::interaction` likewise names the focus, hit-test, and text-input
capabilities returned by `BuildContext`, together with their callback/result and
keyboard value vocabulary. The external fixture retains a focus node, mounts
`Focus`, and observes focus and unfocus notifications. Its headless IME check
only verifies typed capability access with no native owner; it does not claim
platform IME behavior. Runtime owners and adapter constructors are not exported.

### Haptics follow the enclosing `HapticsMode`

`LifecycleContext::haptics` returns the presentation's `HapticsHandle`, switched
off under a disabled `HapticsMode` (ADR-0210 §10). The switch lives here rather
than in `flui-widgets` so the context that hands out the capability applies it:
acquiring the handle depends on the enclosing mode, nested modes compose as an
AND, and a mode change re-runs `did_change_dependencies`, where the widget
re-acquires it. A widget cannot reach an unswitched handle under a disabled
mode. **Tests:** `the_user_preference_suppresses_both_tiers`,
`a_switched_off_subtree_suppresses_both_tiers` and
`turning_the_switch_back_on_reaches_the_mounted_element` in
`crates/flui-widgets/tests/haptics.rs`.

### Drag and drop is a lifecycle capability

`LifecycleContext::drag_and_drop` returns the presentation's `DragAndDrop`
(ADR-0211): the runtime's drag sessions, bound to this presentation's window
and cursor, held weakly. It is installed on the build owner when the
presentation is assembled and reaches every build context the way haptics do;
`build` cannot acquire it, so a drag starts only from a widget's own gesture
or action, never as a side effect of building. **Tests:**
`crates/flui-widgets/tests/drag_and_drop.rs`.

### Build contexts are live during build; there is no detached fallback context

**Rule.** During a `BuildOwner::build_scope` drain, the element being built is taken out of its
slot and built against a borrowed, read-only view of the real tree (`LiveBuildContext`), then put back.
Node fields that survive the take (parent, depth, inherited scope, children) stay readable; only
the element itself is a hole. A component build outside a drain is a framework bug and panics
with a `BUG:` message — there is no inert "minimal" context to fall back to.

**Why.** An earlier shape built every context over a shared empty dummy tree, so
`depend_on`/`find_ancestor_*` silently returned nothing in production. By-value extraction gives
a live tree without re-locking the tree the drain already holds.

**Scope.** The context is only reachable inside build/lifecycle calls, so it cannot be
stashed and used after its element is defunct. Capability acquisition is split out by type (ADR-0078:
`LifecycleContext` in `create_state`/`init_state`/`did_change_dependencies`, `BuildContext` in `build`).

### Inherited reads are O(1) and field-precise; reading is depending

**Rule.** Each element node carries its resolved inherited scope, built at mount and shared by
refcount down runs of non-providers. A provider's scope is one layer holding the types it
publishes, over a shared pointer to the scope above; a nearer provider of a type shadows a farther
one. A lookup scans at most seven layers and then asks one table, so it stays O(1) at any
depth. Where the tables sit depends on provider depth, and on how many share a layer: the layer at each multiple of four
folds its chain into one table, once, the first time a provider four layers below it mounts, and
every provider four to seven layers below it shares that table. A control whose own providers
nest fewer than four deep copies no table, however many providers sit above it. A layer that
64 elements or more hold, as the one a page of rows shares, folds its own chain too and is asked
alone from then on.
`#[derive(Observable)]` generates one `FIELD_<NAME>: &'static FieldOf<Self, T>` constant per field
and `Observable::changed_fields`, which diffs old and new data per field;
`InheritedView::changed_fields` returns it. `depend_on_field(field, f)` records the field's bit and
hands `f` that field; `depend_on_fields(f)` records the bits of the fields `f` asks for through
`Fields::get`, and a lookup that asks for none is an edge with no field, which only a move of what
it finds wakes (ADR-0549 §3). A provider update rebuilds only the dependents whose fields meet the
change; `depend_on` reads the whole value and records every field. Each of these lookups records
a dependency inside a build or a lifecycle hook; one outside them, and one that finds no provider,
records none.

A `Model<M>` of an `Observable` type is one source whose fields are its bits (ADR-0549 §2): a
`Field` read records its bit and `Model::read` the bits its closure asked for, a field write
marks that bit, and `ModelWriteExt::update` marks the fields its `ModelWrite` lent mutably, so no
field changes unmarked. `ReadSignal<T>` reads a signal or a field through a `'static` projection
and has no write. The three handles compare by slot and fields, never by the address of a
`FieldOf`.

**Typing.** A field is a typed constant of its model and every public read depends. There is no
blanket `Data: PartialEq` bound: the diff comes from the opt-in derive. A lookup and a signal read
are edges of one ledger, the reactive
graph's, where an element that publishes is a source (ADR-0549 §1, §3): a provider that changed
marks its source, and the drain's fan-out wakes the readers whose fields meet the change before its
next pop, as it does for a signal.

**Cost.** A lookup is one 48-byte edge on the list of its provider's source and on the list of
its reader, entered by their slots and found at the reader's cursor when a build looks up what its
last build did, in that order. A mark is three stores and a push; the fan-out walks the marked
source's readers once, in the order each first looked it up. A provider's release turns its edges
into tombstones its readers free as they pass them, one store an edge. A memory notice closes the
ledger up to the reads it holds.

### An element of any kind publishes values to its subtree

**Rule.** An `InheritedView` is an element whose only job is to publish itself. A view or a state
that already has an element publishes from it: `StatelessView::provide` and `ViewState::provide`
run right before each build and write `ProvidedValue`s into a `ProvidedSlot` sink
([ADR-0322](../../docs/adr/ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §5).
The element registers each value's type in its node's inherited scope, so `ctx.depend_on::<T, _>`
resolves the nearest provider of `T` whichever kind of element it is, and an element's own reads
resolve above it. The element is a source of the reactive graph's ledger from the first run that
stages a value, as an inherited element is from its mount; a
publishing element gives each type one field of the dependent's `FieldSet`, so a value that
changes wakes the readers of that value only.

**Failure paths.** The hook writes into a staging list and every `update_should_notify` runs
before anything is replaced: a panic in either leaves the published values as they were and is
recorded as `LifecycleHook::Provide`. The replaced values drop after the new ones are published,
the scope marked and the source marked (ADR-0287). The hook runs inside the reactive build
phase of its element, so its signal reads belong to the build that follows. A run that publishes
another set of types re-derives the scope of the element's subtree and wakes every descendant
that looked a provider up.

**Cost.** A replaced value drops and leaves its allocation, empty, to the element's next run, which
keeps two: a value of a type the element published before takes one, so a rebuild that publishes
the same one or two types allocates nothing for them.

**Evidence.** `crates/flui-view/tests/provided_values.rs` runs one table over an inherited view, a
stateless view and a state; `crates/flui-view/tests/perf.rs`' `published_change_*` scenarios hold
the cost of a rebuild that publishes.

### A render view reads inherited data while it is reconfigured

**Rule.** `RenderView::update_render_object` runs from the render element's build half, once per
rebuild (`LayoutBuilder`, `SliverLayoutBuilder` and the persistent headers, which build their
child themselves, push from their update instead and read no inherited data). A view swap only
marks the element dirty; every
caller of an element update schedules a dirty child, so the push follows in the same drain, and a
dependency change reaches the same push. There the context carries the borrowed tree:
`RenderObjectContext::depend_on::<I>` resolves the nearest `I` and looks it up as an edge of the
reactive graph's ledger (a missed provider is an ancestry miss), as `BuildContext::depend_on`
does. The end of the build half drops what the push no longer read, so the dependencies of one
push replace the previous push's and a provider the push no longer read is
pruned: a widget that reads `Directionality` only for a directional alignment stops depending on
it once its alignment is absolute.

**The first build.** `create_render_object` takes the place of the push in an element's first
build: it reads inherited data through the same context and answers an object configured in full,
so no push follows it.

**Containment.** The push checks the render object out of its slot and runs the user hook contained
(`FirstPanic::contain`), with no borrow of the pipeline held; the object is back in its slot before
the panic goes on, staged through the armed lifecycle handoff, so `build_scope` replaces a parented
element with the error view and records one `RecoveredPanic` with `LifecycleHook::Update`
(ADR-0287); the element is not requeued.
`a_render_update_panic_on_a_dependency_rebuild_shows_the_error_view`,
`a_render_object_is_configured_once_with_its_inherited_data` and
`a_direction_flip_reconfigures_preserved_render_objects_in_place` (flui-widgets) pin the three.

### Signal reads subscribe through a private sink

**Rule.** The reactive graph (`reactive/mod.rs`, one `Reactive` per `BuildOwner`) implements
`flui_foundation::read_scope::ReadGraph` — pure reads, enough for `Signal::peek` — and never
`ReaderSink`. `BuildContext` has `ReadScope` as a supertrait, so `sig.get(ctx)` resolves through
the context's scope. The scope pairs the graph with `ElementReads`, a crate-private sink bound
to one element: `make_build_ctx` mints it for the element about to build, and `LiveBuildContext`
subscribes on every read. `BuildOwner::run_build_half` opens the element's build half
(`Reactive::build_half`) before it calls into the element and ends it when the element is back
in its slot, completed when the views came back and no `ErrorView` stands in for them;
`begin_element_build`/`end_element_build` bracket every build in `build_or_recover` and arm only
the build-time refusals, and `release_element` runs on every unmount, in every build: there is
no `signals` feature. `first_state` and `armed_state_hook` hold a hook window
(`Reactive::hook_window`) around a state's hook, inside which a signal read records nothing
(`tests/signal_reads.rs::a_signal_read_in_a_lifecycle_hook_subscribes_nothing`). Writes are the
sealed `SignalWriteExt` trait over a sealed `WriteTarget` (next section). The routing test is
`tests/signal_reads.rs::a_read_in_build_subscribes_through_the_production_context`; the
`Reactive`/`ElementReads` sink pair is pinned by `static_assertions` in the module's tests.

**The ledger (ADR-0549 §1).** Who reads a signal is one ledger of the graph
(`reactive/ledger.rs`): a source at each slot, and a read is one edge on its source's list of
readers, in the order each first read it, and on its reader's list, entered by the element's slot.
No list is entered by a hash. A read finds its edge at the half's cursor, at the edge just read,
or at the source's hint, and walks the reader's list only when the hint misses; the completed end
of the half drops the edges the build no longer read and, when a first read was away from the
cursor, links the reader's list again in the order read. A half that unwound gives each edge it
read back what it held. A write marks its source (`Ledger::mark`, three stores and a push) and
admits the mark through the owner's inbox (`BuildAdmission`), which moves the build premise and
asks for a frame when the mark was fresh; a write no read names does nothing else. The drain's
absorb runs the fan-out first (`Ledger::fan_out`), which wakes each reader that read before the
last mark. A release leaves its source's edges as tombstones, freed when their reader passes them.
`reactive/ledger.rs`'s `the_ledger_answers_as_a_model_of_its_reads_does` checks the ledger against
a plain model over any sequence of builds, marks, fan-outs, releases, unmounts and memory notices;
`tests/signal_reads.rs::changing_read_sets_preserves_peer_rebuild_order` exercises repeated
reads, read-set changes in both directions, the order peers rebuild in and slot reuse.

**Computed values (ADR-0640).** `reactive/computed.rs` holds the edges between sources. A write marks
the computed values behind its source (`ComputedValues::source_changed`) and runs none; a read
(`Reactive::lend_current`) or the drain ahead of its fan-out (`Reactive::settle_computed`) works a
value out. Two rules hold it together: what reads a value that is behind is behind too, so a walk
stops there, and a value an element reads that is behind stands in `listed` until the next fan-out.
`tests/computed_values.rs::a_random_graph_answers_as_if_everything_was_worked_out_anew` checks the
first, and the builds counted in `crates/flui-widgets/tests/computed_and_selected.rs` the second.

### Writes open through a WriterSource

A local invariant (ADR-0086).

**Rule.** `SignalWriteExt::set`/`update`/`set_if_changed` take `&W` where `W: WriteTarget`, a
sealed trait whose graph accessor takes a token only this crate can make
(`reactive/writer.rs`). Application code meets one target: the `&mut EventContext<'_>` an event
callback receives, which derefs to a `Writer`. `Writer` has no public constructor and is neither
`Clone` nor `Send`; an `EventContext` exists only inside `WriterSource::write`. Stateful widgets acquire
their `WriterSource` through `LifecycleContext::writer_source`; render views acquire it through
`RenderObjectContext::writer_source` while registering owner-local interaction handlers.
Neither capability is exposed by `build`'s `&dyn BuildContext`. A detached render context
returns `None`, rather than manufacturing a graph unrelated to a presentation.
`trybuild_ui::ui_tests` pins E0624 for `WriterSource::new`, alongside a compiling
lifecycle acquisition, so graph access does not silently become writer-minting
authority.
The contexts hand out a source over the graph their element reads through
(`ElementReads::graph`), so a source writes into its own presentation's graph and refuses another
graph's handles with `ForeignGraph`. The run-time guard is unchanged and stays authoritative: a
write a widget opens inside its own `build` is refused with `WrittenDuringBuild`. The graph is
not a `WriteTarget`, and no context hands it out: `BuildContext::graph` takes a crate-private
token. Host code writes through `BuildOwner::writer_source` (`writer_source_for(slot)` routes a
cross-thread `UiCommand::SignalWrite` to the presentation that minted the slot), and
`flui_testing::fixture::SignalProbe` serves tests. Only the `testing` feature reaches the graph
itself (`BuildOwner::signal_graph`, which no build context reaches), for minting test signals
and inspecting the ledger of readers; writing still needs a source. An event callback may
return `()` or a write's `Result`; `EventOutcome::report` logs a refused write on
`flui.signals` rather than dropping it silently. A state creates its signals in
`StatefulView::create_state`, so no handle exists before its graph slot does.

The borrowed `Writer` and `EventContext` also implement pure `ReadGraph`: an event's
`peek` observes current values without creating a build subscription. Owner-bound
non-signal mutations use `WriterSource::check_context` before changing state;
it refuses foreign presentation contexts and a build in progress. It cannot prove
the target widget is mounted: the target clears its stored source when detached.
This preflight is not rollback of effects a user callback has already performed.

Pinned by the `reactive/writer.rs` unit tests and `static_assertions`,
`tests/writer_source.rs` (the production context's source rebuilds the reader), the `reactive`
unit test `writes_and_creations_during_build_are_refused` (a write opened in `build` is
refused), `tests/ui/writer_source_minting_is_private.rs` and `build_context_has_no_writer_source.rs`, and the
`tests/ui/signal_write_*`, `unit_closure_*`, `let_bound_*` and `writer_escapes_*` snapshots.

### Signal mutation is commit-on-unwind, not transactional

The unwind half of ADR-0074's write-to-dirty contract.

**Rule.** An `update` closure that mutates its value and then panics leaves the
partial value committed while the slot remains live. Before the original panic resumes, every registered
reader is inserted into the external rebuild inbox as one durable batch. The
batch releases its lock before requesting one frame; a panicking wake therefore
cannot expose only a prefix of the reader set. Signal telemetry runs only after
that enqueue. A failed wake leaves debt on the shared inbox; the next hooked
scheduler call retries it even when every id is already queued. Concurrent
callers never wait behind the external hook: they may race delivery, and a
successful hook acknowledges only the identity token captured before that
hook began. Fresh work replaces the token, so an older success cannot erase a
newer failure and there is no finite counter to exhaust on 32-bit targets. A
reentrant schedule cannot call the hook recursively and receives
one compensating attempt from its outer call. The same debt also covers direct
`BuildOwner`/`ElementOwner` scheduling. If invalidation or
loan finalization panics while an updater panic is already being handled, the
updater's original payload keeps priority.

`set` commits its replacement without running either value's destructor, then
returns the loan and invalidates readers before retiring the old value. A
panicking old-value destructor therefore observes an already-readable
replacement and cannot prevent its readers from being scheduled.
`set_if_changed` likewise keeps its proposed value outside the equality
comparison's unwind boundary, so a panicking `PartialEq` remains the primary
failure and commits nothing even when the proposed value's destructor panics.

The updater is `FnMut`, although the graph calls it exactly once. Keeping the
closure owned outside the caught invocation lets the graph finalize the loan
and invalidate readers before the captures go: when the updater panics, its
captures are destroyed afterwards under containment and the updater's payload
keeps priority (ADR-0281). The same ownership boundary covers pre-invocation
preparation: a panicking refusal telemetry subscriber leaves the uninvoked
updater to be destroyed the same way. Successful callbacks destroy captures
only after loan restoration and reader invalidation are durable.

A valid typed read releases the graph's value loan, then subscribes before a
panic from its user closure resumes. A recovered first build that panics in
`Signal::with` therefore retains the dependency needed for a later write to
retry it without requiring a reentrant `ReadGraph`. Foreign, stale, unbound and
type-mismatched reads still subscribe nobody. Before any caught panic resumes,
every still-owned callback, generic result and cleanup payload is destroyed
under containment, so its destructor cannot replace the chronologically first
panic (ADR-0281). Typed reader closures follow the same `FnMut`-called-once
rule so their captures remain available to that cleanup boundary.

**Not promised.** `update(&mut T)` is not a transaction and cannot roll back an
arbitrary `T` or external effects. Code requiring atomic domain changes prepares
and validates a replacement value before `set`; a future transactional primitive
needs its own consumer and contract. Notification stays deferred through the
existing rebuild inbox and never invokes signal readers inline. An explicit
`Reactive::release` of that same slot from inside its closure remains
authoritative: the value and reader set are no longer live, so no commit
survives to invalidate. Loan finalization returns a still-live value before any
retirement. When a callback has already failed, a released loan's value is
destroyed under containment before that failure resumes, and the release
obligations its destructor runs still run (ADR-0281). Successful callbacks
retire released values normally, outside the graph borrow. Restoration keeps
the value owned by the loan until the slot check completes; a restoration
failure likewise destroys that value before resuming its payload.

Explicit release and element-owned release commit the slot's terminal state,
reader removal and reusable index before retiring its value outside the graph
borrow. Element teardown commits every owned slot before running the first
destructor. A destructor can reenter the graph and allocate a replacement; a
stale release cannot remove that replacement. The departing element itself admits
no new owned slot while its release runs: a destructor that creates one is refused
(`signal_owned_by` destroys the refused value and then panics;
`try_signal_owned_by` drops it after the graph borrow ends). A refusal made while
another refused value's destructor runs retains its value instead of dropping it,
so a value whose destructor recreates itself through the fallible call runs that
destructor once rather than recursing until the stack overflows. Teardown is one
pass even for a value that recreates itself from its destructor
(`owner_release_refuses_signals_its_destructors_reintroduce`). Once a retirement fails, the
remaining values are still destroyed, each under containment, and the first
payload resumes. Release during an active unwind destroys its value too. The
public
`explicit_release_allows_destructor_reentry_and_slot_reuse` and
`owner_release_commits_the_batch_before_the_first_destructor_failure` rows pin
these graph invariants through explicit release and production element removal;
they do not promise recovery of the surrounding element-tree teardown.
`release_during_unwind_preserves_the_primary_failure` pins release during an
active unwind: the value is destroyed and the unwinding failure is the one
observed.

A destructor that panics while the thread is already unwinding aborts, as in
std (ADR-0281). FLUI therefore completes its own loan/invalidation/wake protocol
before destroying a successful callback or retired value, and destroys values
under containment once another panic already has priority. It does not promise
process recovery from two simultaneously panicking destructors inside one
user-owned aggregate.

Pinned by the reactive graph unit tests for replacement/equality/destructor and
updater/wake/telemetry panics,
`flui-foundation`'s subscribe-before-unwind test, and
`tests/signal_reads.rs` for mounted partial-commit and first-build recovery.
Its `released_update_destroys_its_value_before_resuming_failure`,
`released_read_destroys_its_value_before_resuming_failure`,
`released_update_runs_nested_release_obligations` and
`released_read_runs_nested_release_obligations` tests
run in child processes. They pin the primary
payload, released-slot behavior, exact destruction and the next live update.
The companion `released_update_reports_ordinary_retirement_failure` and
`released_read_reports_ordinary_retirement_failure` rows preserve normal released
value retirement: its first destructor failure propagates and the callback
captures are destroyed under containment. The subprocess boundary makes an
abort a table-row failure.

### Reconciliation emits typed events on the live path

**Rule.** `reconcile_children_by_id` emits one `ReconcileEvent` per child disposition (`Mount`,
`Reuse`, `Reorder`, `Unmount`, `Reparent`) through the `flui.tree.reconcile` tracing target, so the
reconciliation stream observed by tools is the production one, not a test-only reconciler's.

The stream is typed and zero-cost when nothing subscribes.

### A GlobalKey read inside its own presentation's frame reports `RegistryBusy`

**Rule.** `GlobalKey::current_element` returns `KeyLookup::RegistryBusy` when called
from inside the frame of the binding that hosts the key: from `build`, a lifecycle hook,
`dispose`, or a layout-builder build, all of which run while `WidgetsBinding` holds its own state
lock. `with_current_state` folds that outcome, like every other miss, into `None` and does not
call its closure. The registry closures take that lock with a non-blocking recursive read and report
`RegistryBusy` when it is held; the UI runtime composite skips a busy member and keeps trying the
others, so keys held by other presentations of the UI runtime resolve normally. The binding is
`!Send` (pinned by a static assertion), so a held lock can only mean re-entry on the owner
thread. Before this rule such a read blocked on its own thread forever. The skip is logged at
`debug`, not `warn`: the running presentation is busy for every read in its frame, so a key
mounted nowhere reports the same skip, and a warning there would fire every frame.
`a_miss_names_why_it_missed` pins the three miss outcomes: `NoActiveRuntime` outside a runtime
scope, `NotMounted` for an unmounted key inside one, `RegistryBusy` from `build`.

Closing a presentation uses the same composite as every other UI runtime entry, the closing
presentation included. Its keys resolve until its tree teardown takes the binding lock (a
lifecycle observer told the presentation is detaching sees them), and resolve to nothing during
the teardown, where `dispose` runs. **Unasserted:** no test pins this.

**Limitation.** A read returns nothing for keys of the presentation whose frame is
running. The exit is to serve those reads from the frame's own tree once the UI runtime owns the
binding by value (ADR-0083). Pinned by
`global_key_lookup_from_build_during_draw_frame_returns_instead_of_deadlocking` (`binding.rs`),
and through the UI runtime by `state_read_across_presentations_during_a_segment_resolves`
(`ui_runtime/tests/global_key_lookup_during_frame.rs` in `flui-runtime`), which reads a key held
by another presentation while the reader's own frame lock is held. For a read from `dispose`
during detach: **Unasserted:** no test pins this.

### An element moves to the image now loaded by `reload::adopt`

`reload` exists only under `cfg(flui_dev_reload)`, which `flui run` passes to a development
build, and with the `testing` feature ([ADR-0394](../../docs/adr/ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md) §2).
`adopt::<E>` is monomorphized in the image that calls it: it compares the element's `TypeId`, and
its size and alignment through the vtable it arrives with, against `E`'s, then moves the same
allocation behind this image's vtable, in the `ElementKind` variant `E`'s sealed `Adoptable` impl
names. The derives and the `impl_*_view!` macros write `View::adopt_element` as `adopt` of the
element they mount, through `__adopt_element!`, a macro of this crate that expands to nothing
without the cfg, so only this crate evaluates it. Pinned by
`each_way_to_implement_view_adopts_its_own_element`,
`an_adopted_element_keeps_its_state_and_its_allocation` and
`an_element_of_another_type_is_handed_back` (`tests/reload.rs`).

A view written by hand keeps the default. A framework crate's generic view that mounts a
family's element (`Memo`, `FutureBuilder`, `FormField`, `Router`) writes `__adopt_element!`
itself, since its element is compiled in the image of its type arguments, and `BoxedView`
adopts as the view it boxes. An element type of this crate's own (`LayoutBuilderElement`, the
root, an error view's) is in the development dylib, never in an image, so it is never behind;
`SliverAdaptorElement<R>` and `PersistentHeaderElement<R>` over an application's `R` have no
`Adoptable` impl and stay behind until a restart.

A render view's element owns its render object outside its allocation, in its node of the render
tree, so `Adoptable::adopt_parts` of the two render families moves that object too. `adopt` asks
first, before it moves the element, whether the render object is the view's `RenderObject` with
its size and alignment here (`PipelineOwner::can_rebox_render_object`); one that is not leaves
both as they were and the adopt is `Refused`, so an element and its render object always run one
image's code. Then `PipelineOwner::rebox_render_object::<P, R>`, monomorphized in the adopting
image, takes the box out of its `RenderEntry`, puts the same allocation back behind this image's
vtable and marks the node for layout (which repaints it) and semantics. No code
of the render object runs, and the pipeline's cell is borrowed only for the check and the move.
Pinned by `an_adopted_render_views_element_moves_its_render_object`.

A parent data box sits in the render child's node but was created by the parent-data view's
element above it (`parent_data_config`), so it carries that element's image. Once a parent-data
view's element is adopted, at the pass, an update or a key's retake, the tree moves the
box on each render child that element provides for (the nearest render descendants with no
nearer parent-data view between) through `ElementBase::rebox_child_parent_data`, which calls
`PipelineOwner::rebox_parent_data::<V::ParentData>` in the adopting image: the same allocation
behind this image's vtable, and the render parent that reads it marked for layout. Its layout
is checked before the element moves, as the render object's is: `adopt` compares
`ElementBase::parent_data_layout` answered through the vtable the element arrives with (the
layout its own image wrote) with the adopting image's, and refuses the adopt when they differ, so
the element and the boxes it wrote move together or not at all (ADR-0393's layout epoch rules
the difference out before it). A box that still does not fit is refused after the move: the update
does not run, and the reassemble is raised to a restart. Pinned, by type in the
pass and by the parent's view at an update, by
`an_adopted_parent_data_views_element_moves_the_parent_data_it_wrote`.

An image names its adopters in a table of its own (`dev_reload::adopter_table`): each derive
and `impl_*_view!` macro writes, beside the `impl View`, a `#[used]` `AdopterEntry` of the view
type's `type_name` and `adopt` of its element into one link section (`__adopter_entry!`), and
the image's entry reads that section's bounds (`__adopter_table!`), which the linker gives each
image for its own section. `AdopterTable` maps the names to adopters once per image; a name two
entries state gets an adopter that refuses, since `type_name` is not promised to be unique. A
derive on a generic type writes no entry, so its element is adopted by its parent's view or
stays behind. The macros, the section and the table exist only under the cfg, and on the hosts
that load images (Linux, macOS, iOS, Windows); elsewhere `__adopter_entry!` writes nothing and
`__adopter_table!` is empty. An entry's `unsafe(link_section)` carries `#[allow(unsafe_code)]`, which a
crate that forbids `unsafe_code` refuses under the cfg. Pinned by
`the_images_adopter_table_names_each_concrete_view_type`
and `a_name_two_adopter_entries_state_refuses_its_elements`.

`BuildOwner::reassemble` takes the image to adopt into as a `ReassembleImage` (`dev_reload`,
outside the cfg): `Lent` with the `ImageCode` the reload hook lent for the UI runtime's version,
which the owner keeps until the next reassemble to a version; `Without` for a version the hook
lent none for, after which the owner keeps none, since the one it kept is an earlier version's;
`Kept` for a reassemble the UI runtime ran on its own command. Before it marks the tree, each
element whose `ElementBase::code_address` the image does not call current is offered to the adopter the image
holds for its view type and put back in its node whatever the adopter answered. Between
reassembles the tree adopts into the kept image at its seams: `ElementTree::try_update` and both
`GlobalKey` retakes adopt an element that is behind by the new view when that view's
`View::code_address` is the image's, else by its type, before the update runs its code, and the
insert adopts a fresh element by its type once its node is recorded, and `mount_root` a root before
its node enters the slab, so a panic of the loader's
`ImageCode` leaves no node stranded. An element whose adopt is refused is not updated: until the
restart it runs the code its memory matches. What the pass left and what the seams found since is
`Adoptions` (the view types behind, the first refused), which `reassemble` returns and also
stores as the owner's copy, which `take_adoptions` drains. A replaced image is retired and
`WidgetsBinding` drops it after its lock, since its `Drop` is the loader's code;
`WidgetsBinding::keep_image_of` gives a presentation installed after a reassemble the image the
others keep. An element or a view answers the address of a function monomorphized for its own
type, so the address is in the image that compiled its code, or in the development dylib for this
crate's own types. Pinned by `a_reassemble_adopts_each_element_behind_by_its_type`,
`an_element_found_behind_after_the_pass_is_adopted_by_its_parents_view` and
`an_element_refused_at_an_update_is_not_updated`.

### The development-reload hook lives here, not in the runtime

`dev_reload::DevReloadHook` ([ADR-0311](../../docs/adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md))
and `DevSceneHook` beside it are the only seams between a host and a reload tool.
It sits in this crate, below the runtime, so the host (`flui-app`) and the tool
(`flui-hot-reload`) each name it without naming each other, and a package reaches it through
`flui-sdk`'s `view` glob re-export with no new SDK item. The trait is the driver half — `attach`, `detach`,
`poll` (a `ReloadEvent::Loaded(CodeVersion)` per new build), `run_entry`, `image_code`
and `applied` (a `ReloadOutcome`, ADR-0393 §3); the per-call seam a code patcher needs arrives with
its first producer (ADR-0311 §7). Both hooks are `'static` and not `Send`: each event loop builds its
own on its owner thread from the factory the application installs, so a hook keeps owner-local state
without a lock.

A scene hook is a trait of its own with one method, `scene_frame`, which draws a window's frame in
place of the widget tree. It lends the scene to a callback so a scene built by a plugin image cannot
outlive it. Both hooks are pinned by the host's tests in `flui-app` (`app/hot_reload/tests.rs`,
`tests/dev_scene.rs`).

### The development-agent hook lives here too

`dev_agent::DevAgentHook` (ADR-0095 §3) is the seam between a host and a tool that serves the
application's semantics tree to an agent (`flui-app`'s driver agent, ADR-0239). It sits here for the
reason `DevReloadHook` does: the host and the tool each name it without naming each other, and a
package reaches it through `flui-sdk`'s `view` glob. A host hands it each window with content
(`window_opened`) and each outcome its reload loop reports (`code_reloaded`). Its calls speak
`flui-protocol`'s schema,
which is why this crate depends on that contract crate. An `AgentWindow` is built only through
the hidden `__runtime::agent_window`, over a `Weak<dyn __runtime::AgentPort>` the runtime
implements, so a package can hold and use one but cannot forge one, and a handle never keeps a
closed window alive. Flutter has no counterpart. Pinned by
`a_window_is_asked_through_the_lease_its_owner_delivered` and the runtime's
`dev_agent::tests`.

A window takes every method one way: through a `WindowLease` (ADR-0421 §1), which
`AgentWindow::lease(role)` asks the owner for and the owner admits by delivering it, one driver
and up to seven observers a window. `WindowLease::call::<M>` takes any `M: WindowMethod`, the
protocol's own type for a row of its method table marked `Agent(window)`, so the seam has no
method list of its own to fall behind the table. The call crosses to the owner as a
`__runtime::WindowCall`, which carries no lease (the id travels beside it, in `AgentPort::call(lease, call)` and `UiCommand::Agent`), erases the method's types behind its
`TypeId` and is opened only as the method it was made for, and is answered on a
`__runtime::Reply` the owner may clone and answer once. `WindowLease::holds` sends the one call
that is no window method, the ask of `session.holds` through the lease (ADR-0421 §6):
`WindowCall::holds` makes it with `SessionHolds`' `TypeId` and a `Reply<WindowHolds>`, and the
owner opens it with `WindowCall::open_holds` before it tries the table's methods, so it is
still opened only as what it was made for. Params that address another window are
refused `invalid_argument` before they are sent. Every failure is the protocol's `ErrorObject`, so
a host relays it as it came. A lease owns one stream (`LeaseStream`, over
`__runtime::LeaseLines`, 1024 lines), where its subscriptions' events and its recordings' rows go,
with an `events.gap` counted for what had no room. `WindowLease::end`, and its drop, send the
lease's end through a `__runtime::LeaseEnd` the runtime made, with a place kept outside the inbox's
bound, so an end never fails for room, follows every call the lease sent and never unwinds.
Pinned by `a_window_is_asked_through_the_lease_its_owner_delivered` and
`a_lease_stream_counts_a_gap_before_the_next_line_that_fits`.

Nothing on the seam blocks to be read. `AgentAnswer::register` and `LeaseStream::register` keep
one `std::task::Waker` each, the last registered, woken once: a reply wakes it after its answer is
in the channel and when its last clone drops unsent, and a stream after its line is queued and
the owner's borrow released (`__runtime::WakeSlot`). A waker is cloned, woken and
dropped with no lock held, and its panic is contained and traced, so the owner that sends goes
on. There is no `impl Future`: an `.await` on the owner thread would wait for a drain that never
comes (ADR-0288 §3). Pinned by the runtime's
`a_conversation_answers_in_order_as_the_owner_drains_and_wakes_its_transport` and
`a_subscription_streams_the_windows_events_as_it_publishes_them`.

### The element tree inspects itself; a view only describes its configuration

`ElementInspect` implements ADR-0242's `InspectTree` over `dyn ElementBase`: the `ElementTree`
with the child managers of its lazy hosts, whose rows are in no `child_ids` list, so a list's
rows are read as its children. The tree names each
node by its generational `ElementId`, so a read from an id whose slot now holds a newer element
answers `SnapshotError::Gone`. A node's kind and module are its view's `type_name`, which every
`Element<V, A, B>` knows from `V`; nothing is recorded at mount. The tree writes the element's
own facts (element kind, module, key, lifecycle, dirtiness, depth, slot) and links the element's
render object. The view writes only its configuration, through the provided `View::inspect`, which
`#[view(inspect)]` on the view derives fills from the type's `#[derive(Inspect)]`. The hook is a
method because stable Rust cannot ask at mount whether `V: Inspect`. The snapshot keeps the
tree's facts (`SnapshotNode::facts`, read with `fact_as`) apart from the view's fields
(`SnapshotNode::fields`, read with `get`), so a view may name a field `lifecycle` or `dirty`
without shadowing the element's fact or diffing against it. Pinned by `flui-testing`'s
`a_counters_elements_link_to_render_objects_that_link_to_semantics`,
`an_id_from_before_a_removal_is_gone` and
`a_views_field_named_as_an_element_fact_reads_and_diffs_as_its_own`.

### One public path per item

An item of a closed module is named at the crate root; an item of an open module is named only
through its module. The closed modules (`binding`, `child`, `context`, `key`, `owner`,
`reactive`, `seq`, `tree`, `view`) are private, and the root re-exports what a widget, package
or render-view author writes with. The open modules (`background`, `dev_agent`, `dev_reload`,
`element`, `environment`, `navigation`, `persist`, `reload`, `testing`) are namespaces whose items are not
also at the root: `element` holds what an element author names (`ElementKind`, the element and
behaviour types, `Lifecycle`, the slots, the builder elements). The root re-exports no other
crate's items beyond the derives of `flui-macros`, beside the traits they implement, and the
vocabulary of this crate's own traits (`ValueKey`, `RebuildReason`, `AppLifecycleState`, the
signal types of `flui_foundation::read_scope`): ids and creation sites are `flui_foundation`'s,
the frame scheduler's handles `flui_scheduler`'s, and the facade and `flui-sdk` name them in
their `foundation` and `scheduler` modules. `prelude` holds the authoring forms only, and no
`tracing` macro.

### The composition-root seam is a hidden module, not a feature

What the UI runtime-owning crates (`flui-runtime`, `flui-app`, `flui-testing`, `flui-hot-reload`)
need from a binding lives in `#[doc(hidden)] pub mod __runtime` (ADR-0081 §4): the owners a
composition root builds and drives (`WidgetsBinding`, `BuildOwner`, `ElementTree` and its
`ElementNode`, the root element and render view, the presentation's capability source, its
`GlobalKeyScope`, `BuildInProgress`, and what a frame's build and a contained panic report), the
`GlobalKey` registry activation, the frame-phase stamp at the build-to-finalize boundary
(`FramePhaseMarker`), the multi-presentation `GlobalKeyRegistryComposite`, and the terminal
lifecycle ladder (`LifecycleSource`). A test that drives a bare owner names it there too. The
module is always compiled, so no build configuration changes what `WidgetsBinding` holds, and it
has no semver promise. The methods it adds to `WidgetsBinding` are on the sealed
`BindingRuntime` trait rather than inherent, so they resolve only where the trait is imported.
`flui::view` and `flui_sdk::view` re-export this crate as a glob module with a private
`mod __runtime {}` that shadows the glob's, so the seam is not reachable through them; a trybuild case
of each pins its E0603 (`flui-sdk`'s `sdk_runtime_is_private`, the facade's
`facade_runtime_seam_is_private`). Pinned from outside the crate by
`tests/runtime_seam.rs`.

### Holds keep a window's screen on, and a window nobody sees has none

`WindowHandle::keep_screen_on` returns a hold, and the screen may turn off once the last one is
dropped. A shared on/off flag, as the systems have it, lets the first of two videos to end turn
the screen off under the second.

`window_handle::screen_hold` decides when the window is asked: while a hold lives and the
published state says that the window is seen (`WindowState::is_seen`). The systems disagree on
this: a Wayland inhibitor and Android's flag end with a covered window by themselves, a Windows
power request and a macOS activity keep the display lit for a minimized one. Decided here, an
application behaves the same on all of them, and a browser, which takes a wake lock from a hidden
page and never gives it back, is asked again as the page is shown. The command goes out before the
state is delivered to the application, and one the window did not take is sent again with the next
state. One it took and could not carry out, as where the system has no power request left, is told
in the log and tried again once the window was out of sight or its last hold was dropped.

### Fullscreen and the way up of the screen end with who asked for them

`WindowHandle::enter_fullscreen` and `WindowHandle::hold_orientation` return holds, so that a page left by
Back, by an error or by a page that covers it leaves no bars hidden and no screen sideways
([ADR-0567](../../docs/adr/ADR-0567-a-page-asks-for-the-phones-screen-while-it-is-shown-and-fullscreen-is-one-word-everywhere.md) §1, §2).

`window_handle::fullscreen_hold` keeps one record of the holds of a window. Fullscreen counts: the last hold
dropped asks for the mode the window had. A window system answers inside the request, later or never, so the
record goes by what the window was seen in and not by what was asked: only a window seen fullscreen can leave
it, and a hold dropped before the answer withdraws the request. After `WindowHandle::set_mode` the mode is the
caller's. `window_handle::orientation_hold` does not count: the newest hold decides, and one that is dropped
gives its place to the one before it. What a hold asked for and what the window is asked for it are two facts:
as the screen is turned for one hold, every other one that keeps it as it is remembers the way up its page had
and asks for that from then on, so no order in which holds go and pages are rebuilt locks a page the way
another left it. A page that is covered keeps its hold, covered too, for the same memory. Unlike a
lit screen, an orientation held by a window nobody sees stays asked for: a request made on its return would
turn the screen under the user's eyes.

### A presentation's URL owner is a slot below the catalog

`navigation` holds `RoutePath`, `NavigationIntent` and the `UrlOwner` trait
(ADR-0330 §5), so the runtime can address a presentation's Router without
naming a catalog type (ADR-0083). The runtime makes one `UrlOwnerSlot` per
presentation and installs it in the presentation's `PresentationCapabilities`,
where a lifecycle hook reads it with `LifecycleContext::url_owner`; the slot
sits in the `__runtime` seam. It is a capability rather than an inherited
scope so that it adds no provider layer above every root. The slot holds owners weakly, oldest first, so it keeps no
Router alive, and a registration removes only its own entry when it drops. Its
`navigate` takes the first live owner out of the slot's borrow before calling
it, so the owner may register, leave or navigate again.

The slot also holds the presentation's one Back root (ADR-0443 §3), registered
by `register_back_root`: in `flui-widgets`, the navigator built under no page,
such as the URL-owning Router's or the home navigator of `WidgetsApp`. It
answers `handles_back` and `pop_back` through the
oldest live root only; a second root is warned about and waits until the first
leaves. The slot holds the root weakly and the returned `BackRootRegistration`
owns it, so the root lives exactly as long as its registration. Which nested
navigator takes a Back is the root's descent, in `flui-widgets`, not the slot's;
the Back key and `NavigationOp::Pop` reach it through the slot as well, and
descend on their own only where `has_back_root` answers `false`.

### Not adopted

A branded `Cx<'build>` token (its role is taken by the `BuildContext`/`LifecycleContext` split,
ADR-0078); a `Mounted<'_>` re-entry token with RAII effect scopes (async and listener re-entry go
through `RebuildHandle` and the UI runtime inbox, ADR-0027 §3; effects are
ADR-0075's subject); shrinking `ElementBase` into a capability-typed `Element<V, P>`.

### A scene-plugin rendering callback has an explicit unsafe lifetime contract

`DevSceneHook::scene_frame` is unsafe: a scene borrow allows cloning layers
and shared annotations whose code belongs to a plugin image. Its caller must
retain none of those image-dependent payloads after the callback boundary,
including an unwinding call. The hook may then unload on the next frame or
on drop. The safe-call rejection example and its compiling counterpart differ
only at the unsafe invocation line, pinning mandatory acknowledgement while
checking the caller's setup. Ordinary worker polling remains safe and unchanged.

The scene callback also receives a pending font namespace reset and returns a
rendering verdict. The host uses the dedicated plugin renderer entry point;
only a true callback result acknowledges that reset. Plugin image replacement
can reuse font IDs for different bytes, so this boundary carries the image
transition independently of an ordinary font cache lookup (ADR-0108).

### Exhausted element identities refuse removal before teardown

An element slot's next nonzero generation is checked before eager removal or
finalized retirement unregisters dependencies, invokes unmount or frees storage.
The checked generation is committed only after slot removal. A caught exhaustion
panic therefore leaves the original occupant live rather than freeing a slot
that could reuse its identity. Subtree removal preflights every live slot it
will finalize before detaching keyed descendants or retiring any node. Under
`DeactivateKeyed`, the snapshot excludes keyed boundaries and their surviving
descendants; those slots require no generation advance. Under `Finalize`, every
node is admitted before deepest-first teardown. Keyed soft removal does not
free storage and does not advance the generation.

The three exhaustion tests of `element_tree::tests` inject the otherwise
unreachable maximum counter, then use the tree's removal, lookup and insertion
surface. Each refuses repeated retirement while preserving the active occupant,
and proves a subsequent ordinary sibling can be removed and replaced without
reviving its stale ID. Unannounced retirement shares the finalized primitive.
Six subtree rows inject exhaustion at the root, intermediate node or leaf for
both removal modes and assert that repeated refusal leaves every occupant,
parent/child link and active lifecycle intact, with no unmount observation.
An independent sibling still retires and remints afterward. A separate exhausted
wrapper row preserves its keyed descendant's active lifecycle and registration
before any soft detach. The terminal keyed subtree control checks that soft
removal preserves the keyed boundary and its exhausted descendant instead of
imposing a generation advance on retained slots.


### Object keys own their identity

`ObjectKey` stores the erased owning `Rc` alone, cloned from the `&Rc<T>` its
constructor takes. `Rc::ptr_eq` compares its allocation identity, while hash
and debug formatting use its data address. Cloned keys keep that allocation
live, so the address cannot be reused while a key compares it; equal values in
separate allocations remain different keys. A key is owner-local: it lives in
views and elements on the owner thread and carries no thread bound (ADR-0323 §4).

The public constructor doctest distinguishes shared and separate allocations.
`object_keys_follow_retained_allocations_through_reorder` in
`tests/production_reconcile_emits.rs` checks that real keyed reconciliation
moves the original elements for equal-valued separate objects and keeps the
source allocation alive after its original owner is dropped.

### Observer containment destroys failed ownership before reporting

**Rule.** Tree emission and outgoing `detached()` callbacks borrow their owned
observer envelopes inside the unwind boundary (ADR-0040). After a caught
failure the failed observer `Rc` is destroyed under containment, and the
payload is kept or discarded through `flui_foundation::panic` before any
diagnostics run. Emission clears the slot without invoking `detached()`;
replacement keeps its newly installed observer. Failure reporting has its own
unwind boundary and discards a competing subscriber payload. A destructor that
panics after an observer callback has already failed cannot replace that
failure (ADR-0281).

Successful `detached()` calls keep ordinary `Rc` retirement semantics. This
boundary does not recover from an abort inside callback code, or from several
panicking capture destructors inside one aggregate. It neither changes the
observer's non-reentrancy rule nor covers `replay_mounts`, whose install
failure policy remains ADR-0040's.

`tests/recovery/observer_recovery.rs` includes isolated observer
children for payloads, final capture envelopes, a competing payload and a
hostile scoped tracing subscriber. Each child verifies that the real tree
mount completes, the failed observer is disarmed and destroyed, and a healthy
observer receives the following builds. Replacement also checks that its new
observer survives an outgoing `detached()` failure.

### Build recovery discards failure payloads under containment

Build failure classification borrows the original payload before reactive
build finalization, the recovery factory or diagnostics can fail; a payload
that is not propagated is destroyed with `discard_payload`, so its destructor
cannot unwind out of recovery (ADR-0281). The recovery factory keeps its
existing failure authority: a factory unwind publishes no successful
build-recovery record.

Committed recovery records are stored before reporting. A subscriber failure
has a separate unwind boundary and its payload is discarded, so it cannot erase
attribution or unwind a returned recovery view. Staged lifecycle reporting is
likewise contained, while its owned diagnostic token is committed only after
the containing replacement succeeds. This does not make recovery factory code
or simultaneous panicking destructors inside one user-owned aggregate
recoverable.

Six isolated tests in
`tests/recovery/build_payload_recovery.rs` exercise original payloads,
subscriber failure alone and in competition, recovery-view capture ownership,
factory failure priority and staged init-state attribution. Each child checks
actual ErrorView or configured-view substitution where recovery commits, the
original hook and element record exactly once, and following healthy builds.

### Lifecycle retirement follows the existing first failure

**Rule.** Lifecycle delivery keeps the first callback or retirement panic
through cancellation and terminal cleanup (ADR-0035). A cancelled callback
envelope is destroyed under containment after a caught failure. Terminal
release shares the active drain's failure accumulator and destroys every later
envelope too, each under containment, once the first ordinary retirement
fails. Subscription and source destruction during an independent unwind
destroy their callbacks (ADR-0281). Cancellation and close still publish their
state before retirement, and healthy eligible listeners receive queued FIFO
events before the original panic resumes. The active drain publishes its
caught-failure status before invoking another callback. Nested cancellation and
source retirement consult that same status, so cancelling a pending callback
after an earlier callback failed destroys its captures under containment and
cannot replace that failure. The status is cleared when drain ownership ends.
`caught_failure_protects_nested_pending_subscription_retirement` covers an
earlier callback panic, a later callback cancelling a pending capture, queued
FIFO delivery and the next healthy operation in a bounded child.

Rejected lifecycle admission owns its incoming generic callback even though no
listener was registered. Closing/closed-source rejection releases the state
borrow before retirement. After a caught failure in the active source drain the
callback is destroyed under containment without calling its body; during an
independent unwind, including a dead weak source, it is destroyed by that
unwind. Ordinary rejection destroys captures and allows their destructors to
query the source without a borrow conflict.
`caught_failure_destroys_rejected_lifecycle_callback`,
`live_source_rejection_during_unwind_destroys_captures` and
`dead_source_rejection_during_unwind_destroys_captures` join the public containment
family. They preserve the original string failure, prove queued FIFO tail/terminal
delivery or independent unwind, check exact destruction, then a fresh source's
next operation.

With no prior failure and no active unwind, callback retirement keeps ordinary
Rust destruction semantics. A destructor that panics while the thread is
already unwinding aborts, as in std. Live callbacks that panic without
cancelling remain registered, as before.

`tests/recovery/lifecycle_recovery.rs` exercises self-cancellation,
competing payloads, terminal cleanup, first retirement failure, and
subscription/source Drop during independent unwind in bounded children.
Healthy FIFO delivery, exact destruction counts and the next source operation
distinguish containment from lost work;
`successful_lifecycle_cancellation_retires_captures_and_keeps_fifo` ensures
ordinary successful cancellation still releases captures.

### Async snapshot publication precedes generic retirement

**Rule.** Future and stream completions construct their incoming snapshot and
publish it under the subscription-generation fence. Old snapshot retirement
and the matching rebuild request run after the slot Mutex is released. If old
retirement panics, rebuild scheduling is still attempted; the first panic then
resumes, and a competing wake payload is discarded (ADR-0281). The new snapshot already
belongs to the slot, so unwinding the old value cannot destroy it. Inline future
completion still suppresses a redundant rebuild and keeps its `Done` guard.
Connection-state-only transitions preserve owned data/error without retirement.
Stale incoming values retire outside the slot lock and schedule no rebuild.

The task that panicked remains failed under the driver's policy. Recovery means
that the queued next build can read the published snapshot and a fresh keyed
subscription can publish again. This does not promise continued polling of the
failed producer, arbitrary user-builder containment, or recovery from two
panicking fields within the first ordinary retired aggregate.

`tests/recovery/async_snapshot_recovery.rs` includes FutureBuilder and
StreamBuilder children for old retirement alone, competing old/new values, and
old retirement plus a failed rebuild wake. Each observes the committed incoming
value on a real build without test-induced dirtiness, then changes the key and
observes a second completion.

The borrowed caller Arc stays live through retirement and wake catches. After
an accepted-update failure the first failure resumes and the slot keeps no
extra owner: disposal of the failed producer or element destroys the published
incoming value normally (ADR-0281).

### GlobalKey identity exhaustion is permanent

`GlobalKey::new` issues every identity in `1..=u64::MAX` once, then refuses
all further allocations. Zero is an internal exhaustion sentinel, never a key.
The atomic transition publishes the last identity and sentinel together, so
catching a refusal cannot wrap the allocator into an earlier identity. This
changes identity admission only; GlobalKey registries remain UI runtime-owned.

`exhausted_global_key_counter_never_reissues_an_identity` joins the existing
private `element_tree::tests`. It drives the production mint helper
with a local terminal counter because a consumer cannot exhaust the real
identity space. It admits both final identities, catches repeated refusal and
checks subsequent ordinary allocation from an independent local counter.

### Closed presentation authority

Closing a presentation withdraws its signal graph, external build inbox,
rebuild handles and local and UI runtime GlobalKey lookup before any optional
terminal callback runs
([ADR-0123](../../docs/adr/ADR-0123-exceptional-presentation-close.md)). The
closed graph refuses reads, writes and new signals with
`SignalError::OwnerClosed`, and a saved writer reports its owner detached. Key
owners are removed from their registries before they are dropped. A
`LifecycleSource` drain runs every eligible callback before propagating its
first failure; in preserving mode the host skips the optional rounds after it
while the required terminal commits still happen. The value or closure a closed
graph rejects is dropped normally, during an unwind too
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)).

### Dropping a build owner raises nothing

`BuildOwner::drop` reclaims its global keys and tells the tree observer `detached()`, contained,
and never resumes a failure; the element tree drops a `ReconcileGuard` that only resets a cell.
A `dispose` that panics while a presentation tears down is contained and recorded per element, so
the tree's teardown is no source of the failure a presentation raises.

### Independent child and contained payload retirement

**Rule:** `StaticChildren` withdraws its independently owned views and its
mapper before retiring any of them. The first failure propagates and the
remaining children and the mapper are still destroyed, each under containment
(ADR-0281); healthy destruction is ordinary, and
aliases keep their owners.

**Rule:** a contained child create, mount or update failure, and a swallowed
dispose, deactivate or render-unmount failure, take custody of the opaque
payload before diagnostics or recovery run. The payload stays the first failure
(a later one is discarded under containment) through
competing factory or reporting failures, and healthy siblings and the next
operation proceed.

**Limits:** a destructor that panics while the thread is already unwinding
aborts, as in std (ADR-0281).

**Pinned by:** `tests/recovery/static_children_retirement.rs`,
`tests/recovery/child_payload_recovery.rs` and
`tests/recovery/lifecycle_hook_payload_retirement.rs`.

### Close guard and flush registry settle on the owner's turn

A presentation's `CloseGuard` is one owner-thread state shared by its holds,
pending closes and change futures. A refused close is recorded once per
`CloseReason`, each recording with its own epoch, so a `PendingClose` resolved
late never removes a newer recording of the same reason. Releasing the last hold
makes one close due and consumes every recording; `discard_and_close` does the
same past the holds. Every transition commits and drops its `RefCell` borrow
before it signals `OwnerNotify`, and nothing wakes inside the transition: the
owner's `settle` returns the due close, whether the presentation now holds
anything where that changed (its window is told, ADR-0645), and the wakers, which it wakes
inside its own containment boundary. A signal the owner cannot receive loses
nothing, since the next settle finds the transition.

The `FlushRegistry` keeps at most one write in flight per name and the latest
owed bytes behind it. A write is a future that asks the storage on its first
poll, so a write the IO pool refuses or drops never reached the storage, and
its drop keeps the bytes owed. A failed write keeps its bytes with the failure
until newer bytes replace them or `flush_within` writes them. An edit based on a
version is rebased onto the last confirmed write when the same publisher made
it and has not loaded since, and refused with `StorageError::Conflict` when another publisher did. The
registry's lock is never held while the storage, the pool or `OwnerNotify` runs.

`LifecycleSource::claim_close_delivery` latches: one token per presentation,
which records `Completed`, or `Interrupted` when dropped unfinished; neither is
claimed again. `BuildOwner::drop` ends an installed tree observer's stream with
`detached()` once, outside any borrow of the owner, and skips it while the
thread unwinds.

**Pinned by:** `tests/element_lifecycle.rs` (`releasing_the_last_hold_queues_one_close`
and its close-guard siblings), `flush_registry::tests` (in-crate),
`lifecycle::tests` (in-crate) and
`dropping_an_owner_with_an_observer_detaches_it_once` in
`tests/build_owner.rs`.

### A window opened through `Windows` is owned by its `OpenWindow`

`WindowTable` (`src/windows/table.rs`) holds the rules of ADR-0446 for every
host: a host implements `WindowHost` and reports back through `installed`,
`failed` and `closed`. The table, `WindowHost` and `OpenTicket` are the host
seam and are reached through `__runtime` only; a host builds the capability
with `WindowTable::windows`. The table keeps a record while its window is
opening or open, at most `WindowTable::MAX_OPEN`, and a record leaves it as
soon as the window failed, closed or its open was cancelled; the
`OpenWindow`, while the opener keeps it, holds the same record to read its
state. One field, `Keeper`, says who keeps a window and what the loop owes it
once it is open, so a drop, `close_now` and `detach` each change one value. A
drop calls `WindowHost::cancel` with nothing borrowed and decides on the
state it finds afterwards, since the host may install or fail the window from
inside the call; a host that cancelled hands the root back and drops no user
value itself. A drop asks the window to close, at once or once it is open;
`close_now` closes it without asking. A window the host reports that no
record keeps (a second installation of one open at another address, one
installed before the host refused or panicked in `open`, one whose open
failed once installed, one whose open was cancelled) is closed without asking. Every transition commits
the record through `flui_foundation::panic::commit`; host calls, wakers and
the destructors of replaced values and of a root handed back run from its
outbox after the borrow is released, so a host that closes a window from
inside `ask_close`, or code that opens and drops windows there, finds the
table unborrowed. Dropping the table fails a pending open with
`OpenError::LoopGone` and reads an open window as closed.

**Pinned by:** the `windows` module of `view_it` (`tests/windows.rs`).
