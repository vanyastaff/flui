# ADR-0549: A reactive read is an edge of one ledger, and a field of a model is a bit of its source

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-27
- **Supersedes:** [ADR-0074](ADR-0074-realm-scoped-signals.md) §5.2 only for its first two
  bullets (how a read is recorded and where reader sets are kept); §5.3 only for how a write
  reaches its readers (the diagram, the first two bullets, the re-entrancy bullet for a read
  inside a read, and "durably enqueued as one batch" in the unwind bullet); §5.5 in full; §5.10
  and §8.1 only for the account of how readers are scheduled; and the first Negative of §6
- **Supersedes:** [ADR-0085](ADR-0085-reactive-core-placement-and-phase-subscribers.md) §2 only
  for `ReaderSink::subscribe`, which takes a second argument, and for the list of handles in
  `read_scope`, which gains `FieldSet`, `FieldMask`, `Observable`, `FieldOf`, `Model`,
  `ModelSender`, `Field`, `ReadSignal` and `Fields`
- **Related:** [ADR-0074](ADR-0074-realm-scoped-signals.md) (signals: §5.2, §5.3 and §5.5 state
  the rules this record restates for reads), [ADR-0085](ADR-0085-reactive-core-placement-and-phase-subscribers.md)
  (§2 the read contract this record widens by one argument; §4 the phase-typed readers this
  ledger has room for), [ADR-0086](ADR-0086-signal-writes-through-event-context.md) (who may
  write, unchanged), [ADR-0075](ADR-0075-derived-state-and-effects.md) (derived values, not
  decided here), [ADR-0187](ADR-0187-missing-inherited-dependencies.md) (a lookup that finds no
  provider is an edge), [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md)
  (§5: any element publishes values), [ADR-0448](ADR-0448-a-derived-view-without-partialeq-compares-field-by-field.md)
  (§2: which handles a view compares by identity), [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md)
  (commit, then user code), [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)
  (the first panic is kept), [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (§1: owner-thread state is `Rc` and `RefCell`), [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md)
  (slot generations), [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (which check holds a rule), [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (how a cost is held), [ADR-0496](ADR-0496-an-act-answers-with-the-application-code-that-ran-for-it-and-a-mark-is-a-line-a-developer-adds.md)
  (the trail entry of a write)
- **Sources:** `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7` (3.50.1),
  `androidx/androidx@bd68362782016681b60bc8f0a8824e02e823aae1`,
  `stackblitz/alien-signals@8734d386d925025d0e99419bd9161c17b112c5ee` (3.2.1),
  `vuejs/core@6eb29d345aa73746207f80c89ee8b37ff7b949c9` (3.5.13),
  `preactjs/signals@75a56dac47bf6a3f5d849e1e69f4dbfd0df68f3a`,
  `swiftlang/swift@1ff1cc1170617ab23ab74aa8b741c8daca1903f6` (swift-6.2-RELEASE),
  `swiftlang/swift-evolution@d0aae69cad105358714847c79c2d4be5f16019fb`, and the published crates
  `reactive_stores` 0.4.4 and `dioxus-stores` 0.7.10, cited inline

## Context and problem statement

`flui-view` records who reads what in two places. A signal's readers live in the reactive graph
(`crates/flui-view/src/reactive/`), an inherited value's readers in the build owner's
`InheritedDependencies` (`crates/flui-view/src/owner/inherited_dependencies.rs`). ADR-0074 §5.5
keeps both and leaves their unification open. The facts below are read at `c2a068059`; a path
with no crate is under `crates/flui-view/src/` or `crates/flui-view/`.

| Fact | Evidence |
|---|---|
| A signal's readers and an element's reads are two `Membership` sets: four entries inline, then a `Vec` with an `FxHashMap` of positions | `reactive/membership.rs:15-23`, `reactive/mod.rs:133`, `:211` |
| A read in `build` borrows the graph three times, moves the value's box out and back, and looks the element up in a hash table | `reactive/mod.rs:1024`, `:1043`, `:817-831` |
| A write copies the reader list twice, takes the cross-thread inbox's lock and hashes each reader into it | `reactive/mod.rs:1175-1189`, `reactive/membership.rs:118`, `owner/build_owner/external_scheduler.rs:59-71`, `owner/external_build_inbox.rs:107`, `:296-308` |
| The drain's absorb then hashes each reader three more times and reads its depth from the tree, and the pop that builds it hashes it twice more | `owner/external_build_inbox.rs:146`, `owner/build_owner/build_pass.rs:981-996`, `:484-488`, `:610-613` |
| The inbox is three `CrossThreadMutex` fields, and a signal write on the owner thread passes through them: the "Not" column of "State only the owner thread touches" | `owner/external_build_inbox.rs:164-166` |
| An inherited read is one 48-byte `Edge` on two intrusive lists. The reader's list is entered by its element's slot, the provider's through a hash table of the providers something reads. A provider that changed walks its list and pushes each dependent on the dirty heap at the depth the edge carries | `owner/inherited_dependencies.rs:47-65`, `:97-99`, `:122-171`, `owner/element_owner.rs:492-516` |
| Reset on build, and "a build that unwound keeps its reads", are written once in each registry | `reactive/mod.rs:701-733`, `:762-798`; `owner/build_owner/build_pass.rs:620-639` |
| The two registries order a source's readers by different rules: a provider's stand in the order each first read it; a signal's reader that builds leaves the list and joins it again at the end | `owner/inherited_dependencies.rs:3-4`; `reactive/mod.rs:701-721`, `tests/signal_reads.rs:221-243` |
| A lifecycle hook's read is kept by one registry and dropped by the other: an inherited value read in a hook stays a dependency until its reader is deactivated; a signal read there is subscribed at the read and forgotten by the build that follows | `element/behavior.rs:64-83`, `owner/inherited_dependencies.rs:181-191`; `context/live_build_context.rs:200-203`, `reactive/mod.rs:701-721` |
| The two registries make a read visible to a write at different moments. A signal read is applied at the read. An inherited read is pushed onto a buffer of the drain and applied after the build, because its ledger is the build owner's and "the tree is read-only during a build" | `reactive/mod.rs:817-831`; `context/live_build_context.rs:62`, `owner/build_owner/build_pass.rs:866-872` |
| Between a build and the place its inherited reads are applied, code the framework does not own runs with the write guard down: the tree observer, the build profile, the application's error view | `owner/build_owner/build_pass.rs:618`, `:634-638`, `owner/build_owner/first_build.rs:176-177`, `element/behavior_commons.rs:229-233` |
| A signal write with no reader asks for no frame and moves no build premise | `owner/external_build_inbox.rs:296-301`, `:375-378` |
| A provider that leaves searches each reader's list for the edge before the one it frees: a walk of the reader's edges for every edge released. A signal's reader set removes a member in O(1) | `owner/inherited_dependencies.rs:201-228`; `reactive/membership.rs:60` |
| `depend_on_field(mask, f)` hands `f` the whole provider, so the mask and the read agree only by the author's care, in 13 accessors of `MediaQuery` alone; its doc says no field can be read without depending on it | `context/build_context.rs:808-809`, `:845-851`, `environment/media_query.rs:250-404` |
| A write to a signal of 600 readers and its frame take 0.68 ms against 0.64 for one `setState` on the readers' parent (release, 2026-12-25): about 70 ns of scheduling a reader | ADR-0074 §5.10, §8.1 |
| Which sources an element owns is a third table, a hash map from the element to its slots, hashed when a slot is created for an element and when one is released | `reactive/mod.rs:214`, `:448`, `:640-644`, `:849-855` |
| No catalog widget takes a signal as an input yet: the six matches are three doc examples and three private fields | `git grep 'Signal<' -- crates/flui-widgets/src 'packages/*/src'` |

Two more records wait on the same structure. ADR-0085 §4, which its own note marks as not
accepted, asks for readers typed by phase (element, layout, paint). ADR-0075 (Proposed) asks for
derived nodes evaluated without glitches. Each would add a third and a fourth rule set to
whichever registry it lands in.

The 20-field form of ADR-0074 §5.6 is twenty signals, twenty allocations and twenty reader sets,
and its Save cell holds twenty edges.

Which structure records a reactive read, so that a signal, a field of a model and an inherited
value are one kind of dependency with one rule set, a write costs the same for any number of
readers, and a field read is a dependency on that field by type?

## Decision drivers

- One owner for "who reads what". Two registries are a rule written twice, and three of those
  rules already differ between them: the order peers rebuild in, what a lifecycle hook's read
  does, and when a read becomes visible to a write. "Recurring defects" lists both the copy that
  misses its source and the rule held twice.
- State only the owner thread touches is `Rc` with `RefCell` (ADR-0323 §1). Who reads a source
  and which sources changed are such state. The wake of a frame is shared with other threads
  and stays where they reach it.
- A write is one committed step before any code the graph does not own runs (ADR-0287). A step
  that cannot stop part-way needs no rule for the prefix it leaves.
- A write costs the same for 6 readers and for 600. One turn often writes a source more than
  once (the fields of a form, a stream of pointer moves, a loop in a handler), and the readers
  are computed once per drain, where the tree is at hand.
- No hash of a reader or of a source, and no allocation, in a read, a write or the ledger's walk
  of a fan-out whose shape did not change. The ledger holds no table that is keyed by a hash,
  and a model of F fields is one allocation.
- A release costs the edges of the source released, whatever else their readers read.
- A write nobody reads costs no frame, as today.
- The compiler holds that reading a field depends on that field, and that writing a field marks
  it. A mask passed beside a closure holds neither.
- The unit of rebuild stays the element (ADR-0074 §1.3). Granularity below it is not bought.
- A widget input reads and cannot write, and exists before the catalogs take inputs.
- Layout and paint readers, and derived values, get an edge kind and a fan-out arm, not a
  registry each.

## Considered options

1. **Keep two registries and tune each in place.** The graph keeps `Membership` and the inbox;
   the build owner keeps its ledger; a provider keeps `#[derive(InheritedData)]` masks.
2. **A derive that expands to one signal per field.** `#[derive(Observable)]` is sugar over N
   slots, and the registries stay as they are.
3. **A registrar per object, keyed by field path.** Swift's Observation, Leptos's
   `reactive_stores` and Dioxus's stores: each observable value owns a table from a field's path
   to its subscribers.
4. **Versions pulled at build time, with no reader lists.** A source keeps a version, a reader
   the versions it saw, and each frame asks every mounted reader whether one moved.
5. **One ledger of edges with field masks, and a write that walks its source's list.** A signal,
   a model and a publishing element are sources of one arena. A write visits the edges of its
   source, as `notify_dependents` does today, and lists the readers it woke for the drain.
6. **The same ledger, a write that marks its source, a fan-out in the drain, and a read that is
   an edge from the read on.** A write records which fields changed. The drain walks a marked
   source's edges once, before its next pop, and a count of marks on the source tells a reader
   that read before a mark from one that read after it. A read finds or adds its edge at the
   read; the end of the build half only drops what the build no longer reads.
7. **Option 6 with each read buffered to the end of its build half.** A read appends a record to
   a buffer of the ledger, and an apply after the build moves the buffer onto the edges, as the
   build owner's ledger does today.

## Decision

Chosen option: 6, because it has a single owner for a read and a field dependency the compiler
checks, as option 5 has, and a write whose cost does not depend on its readers, which option 5
gives up. The ledger is the build owner's taken to its end: that ledger already holds an
inherited read as an edge on two lists with a field mask, and a signal read is the same edge
with another kind of source. It is not option 7, because the one reason the build owner's ledger
buffers a read is gone once the ledger is the graph's: a read already borrows the graph, so the
edge can be written there. A read is then handled once, it is visible to a write from the read
on, and no rule has to cover a mark made between a read and its apply. Both options keep a
scratch for each build half (`touched` here, the buffer there); this one grows with the
distinct edges a build reads, the buffer with its reads.

### §1 One ledger holds every read, and a write marks its source

**The vocabulary a reader names** is in `flui_foundation::read_scope`. `FieldSet` and
`FieldMask<M>` move there from `flui_view::view` (which re-exports them), and the sink takes the
fields a read named:

```rust
pub trait ReaderSink {
    /// Record that the sink's reader read `fields` of `slot`. A stale or foreign slot is ignored.
    fn subscribe(&self, slot: SignalSlot, fields: FieldSet);
}
```

`FieldMask::erase`, which lowers a typed mask to a `FieldSet`, and `FieldSet::from_bits`, which
`flui-view` uses for the bit of a published type (`element/provided.rs:198`, `:207`), become
`pub` for the graph's crate, as `Signal::from_slot` is. What the fixture
`field_mask_erase_is_private` held, that an application cannot record an untyped set as a
dependency, is held where a set is consumed: a `ScopeRef` yields no sink
(`scope_ref_exposes_no_graph`), `depend_on_inherited_fields` takes the crate token
(`depend_on_inherited_fields_needs_token`), and `clippy.toml` lists `FieldMask::erase` and
`FieldSet::from_bits` under `disallowed-methods`, expected at the call sites of `flui-foundation`
and `flui-view` (ADR-0303).

**The ledger** is the graph's, one per presentation, in `flui_view::reactive`, private to the
crate:

```rust
/// A signal, a model, or an element that publishes to its subtree.
struct Source {
    /// `None` for a publishing element, whose values are its element's.
    value: Option<Rc<RefCell<dyn Any>>>,
    owner: Option<ElementId>,
    /// The fields some read names. It gains a field at the read, is made exact by a fan-out of
    /// this source, and is emptied when its last reader leaves: between those it may name a
    /// field nobody reads any more, never miss one.
    read: FieldSet,
    /// The fields marked since its last fan-out.
    dirty: FieldSet,
    /// Its readers, in the order each first read it.
    first: EdgeAt,
    last: EdgeAt,
    readers: u32,
    /// The marks it took since its last fan-out. Saturates.
    marks: u32,
    /// The edge the latest read of this source found or added, or the one a walk of its
    /// reader's list set: a guess, accepted only when the edge there names the reader and this
    /// source. See "A read is an edge".
    hint: EdgeAt,
    /// Whether the dirty list holds this slot. A release leaves it set.
    listed: bool,
}
const _: () = assert!(size_of::<Source>() <= 64);

/// What one reader reads from one source.
struct Edge {
    /// `SourceAt::ABSENT` for a lookup that found no provider, `SourceAt::RELEASED` for an edge
    /// whose source was released, `SourceAt::FREE` for a free place.
    source: SourceAt,          // u32
    /// The source's `marks` when the reader's latest build half first read it.
    seen: u32,
    reader: ElementId,
    build: FieldSet,           // the fields its latest build read
    lifecycle: FieldSet,       // the fields a lifecycle hook read
    next_of_reader: EdgeAt,
    previous_of_source: EdgeAt,
    next_of_source: EdgeAt,
    /// For a lookup of a publishing element, found or not: whether the latest build, and whether
    /// a lifecycle hook, looked it up, whatever fields each then asked for. Empty for a signal
    /// or a model.
    looked: Lookups,           // u8: BUILD, LIFECYCLE
    /// Whether the build of the half in progress read it. `Ledger::touched` then holds what it
    /// held before.
    in_half: bool,
}
const _: () = assert!(size_of::<Edge>() <= 48);

/// The build half in progress. The ledger holds at most one. `begin` sets `reader`, `cursor` to
/// the reader's first edge (`EdgeAt::END` for none), `found` and `absent` to `EdgeAt::END`,
/// `last` to `None` and `relink` to `false`.
struct Half {
    reader: ElementId,
    /// The edge the last read found or added.
    found: EdgeAt,
    /// The edge after the last one a first read of this half found: where a build that reads
    /// what its last build read, in that order, finds its next edge.
    cursor: EdgeAt,
    /// The reader's edge of the lookups that found no provider, which has no source to carry a
    /// hint, once a read or the walk met it.
    absent: EdgeAt,
    /// `Some` once the half walked the reader's list: its last edge, where a new one is added.
    last: Option<EdgeAt>,
    /// Whether some edge was first read in this half away from `cursor`: the completed end then
    /// links the reader's list again.
    relink: bool,
}

/// What an edge held before the build of the half in progress first read it.
struct Touched { edge: EdgeAt, build: FieldSet, seen: u32, looked: bool }
const _: () = assert!(size_of::<Touched>() <= 24);

impl Ledger {
    fn begin(&mut self, reader: ElementId);
    fn end(&mut self, completed: bool);
    /// A read of a signal or a model, through the reader's sink. Never called inside a hook
    /// window: `Reactive` returns before it borrows the graph.
    fn read(&mut self, reader: ElementId, source: SourceAt, fields: FieldSet);
    /// A lookup of a publishing element. `None`: no provider answered. `hook`: a hook window
    /// is open (`Reactive::in_hook`).
    fn look_up(
        &mut self,
        reader: ElementId,
        source: Option<SourceAt>,
        fields: FieldSet,
        hook: bool,
    );
    fn mark(&mut self, source: SourceAt, fields: FieldSet) -> Marked;
    /// Appends each woken reader with its reason to `landed`.
    fn fan_out(&mut self, landed: &mut Vec<(ElementId, RebuildReasons)>);
    fn release(&mut self, source: SourceAt);
    /// Whether an edge with a lookup ended.
    fn deactivate(&mut self, reader: ElementId) -> bool;
    fn unmount(&mut self, element: ElementId);
    fn looks_up_a_provider(&self, reader: ElementId) -> bool;
    fn release_room(&mut self);
}
```

`Source` slots are minted through `GenSlots` (ADR-0313), as signal slots are today. Every list of
the ledger is entered by a slot and none by a hash. A source's list of readers starts at the
source. A reader's list of edges and an owner's list of sources start at the element's slot of
one dense table, eight bytes an element slot (`EdgeAt` and `SourceAt`), where the edge names its
reader and the source its owner, so a slot another element took since is no answer. A lookup
still finds its provider by type in the node's inherited scope, which this record leaves as it
is.

`InheritedDependencies` with its `DependentRecord`, `Membership`, `Inner::element_reads`,
`Node::element_readers` and `Inner::previous_reads` are deleted. So is
`Inner::owned_by_element`: `Source::owner` already names the element, and the sources of one
owner are a list whose two links stand beside the source slots, eight bytes a source, as the
generation of `GenSlots` stands beside them. Creating a source for an element costs O(1) and
hashes nothing; releasing one, and releasing each source of an unmounted element, costs O(1)
and one step for each edge of that source, where the table hashes the element each time and
scans its entry to release one. A publishing element's source is on its element's list and
leaves with it. `crates/flui-view/src/reactive/` then holds no hash table.
`BuildOwner::dirty_reasons`, the hash map the absorb and the pop consult for every woken reader,
becomes entries reached through `flui_foundation::SlotIndex<ElementId>`, which compares the
whole key at the slot. The index has a position for every slot up to the highest one queued, so
up to 32 entries are scanned and only a longer queue makes it. A slot holds one entry: an id older than the entry at its slot is of an
element that has left, takes none and leaves the entry of the element queued there now.

**An edge place is freed by its reader alone.** An edge has one link on its reader's list and
no link back, so taking an edge off that list from the source's side would search the list, as
`InheritedDependencies::release_provider` does: a walk of the reader's edges for every edge
released, which for a reader of 10 000 sources that all leave in one frame is 5·10⁷ steps.
`Ledger::release` does not take them off. It walks the source's list once, sets each edge's
`source` to `SourceAt::RELEASED`, clears the source and gives its slot back: one store an edge.
Such an edge is a tombstone. It is on no source's list, no read, hint, fan-out or
`looks_up_a_provider` answers with it, and it keeps its place on its reader's list until that
reader passes it: the walk that ends a completed build half, the reader's deactivation and its
unmount free the tombstones they meet, and so does `release_room`. A reader holds at most as
many tombstones as it had edges, so they do not grow, and a place another edge takes is never
still linked on a list (`an_edge_place_is_taken_again_only_after_its_reader_dropped_it`,
`perf_scaling_a_release_costs_the_same_whatever_else_its_readers_read`). An unmount drops each
edge of the reader through the doubly linked list of its source, O(1) an edge.

`Ledger::release_room` gives back the room the arenas, the dirty list and `touched` grew beyond
what they hold, moving each edge past the held count into a free place before it without
changing the order of a list, as `InheritedDependencies::release_room` does. It first ends a
half left open, as `begin` does, so no `Half` or `touched` names a place it moves.
`BuildOwner::reclaim` calls it through the graph under memory pressure, and the test
`the_ledger_of_reads_gives_back_the_page_that_left` keeps its name and asserts the same two
things through the ledger: the bytes given back and the order of the readers left.
`BuildOwner::inherited_dependents`, which `flui-testing`, `tests/inherited_dependency.rs` and
`tests/provided_values.rs` read, answers from the list of the source the publishing element
owns, whose slot the element keeps.

The edge is 46 bytes of fields in 48. The kind of a layout or paint reader goes into the two
spare bytes when the render drivers of ADR-0085 §3 exist: a `u8` beside the reader's id, with one
more arm of the fan-out. An enum of two ids has no niche for its tag and would make the edge 56
bytes.

**A build half has one reader, and `run_build_half` alone opens one.** The hooks, the `provide`
and the `build` of one element run inside `BuildOwner::run_build_half`
(`owner/build_owner/build_pass.rs`), which the drain's pop, a first build and the test helper
`BuildOwner::build_alone` all go through. It opens the half before it calls into the element and
ends it when the element is back in its slot:

```rust
impl Reactive {
    /// Opens the build half of `reader` (`Ledger::begin`).
    pub(crate) fn build_half(&self, reader: ElementId) -> BuildHalf;
    /// Opens a hook window: sets `in_hook`, a `Cell<bool>` of `Reactive` beside the graph's
    /// `RefCell`, so opening and closing it never borrow the graph.
    pub(crate) fn hook_window(&self) -> HookWindow;
}
/// The open half. Dropped without `end`, it ends as a half that unwound.
pub(crate) struct BuildHalf { /* Reactive */ }
impl BuildHalf {
    /// `completed`: the build returned its views and no `ErrorView` stands in for it.
    pub(crate) fn end(self, completed: bool);
}
/// The open window. Its drop puts back the `in_hook` it found, when the hook returns or unwinds.
pub(crate) struct HookWindow { /* Reactive, the previous `in_hook` */ }
```

A window opened with no half open changes nothing a read records, since such a read records
nothing: `armed_state_hook` opens one for `activate` from a reconcile
(`element/behavior.rs:1193`, `element/stateful_render.rs:206`), which receives no context.
`hook_window` asserts nothing about a half.

`run_build_half` passes `completed` as "the views came back and `build_recovered` is not set",
the one place that knows both. Its three callers call nothing of the ledger: the calls of
`forget_build_reads`, `record_reads` and `drop_unread` and the `records` argument go.
`Reactive::begin_element_build` and `end_element_build` keep their names and what they arm: the
element that builds, the phase and the build-time refusals. They lose the read set and
`end_element_build` its `completed` argument, so "this build completed" has one holder.

No half is nested: a first build ends the half of each element before it pushes the children
(`owner/build_owner/first_build.rs`), and a drain holds `&mut BuildOwner`. The drop of
`BuildHalf` takes `try_borrow_mut` and ends the half, so an unwind that leaves `run_build_half`
part-way closes it. An unwind that begins inside the ledger drops its `RefMut` in its own frame,
before it reaches that drop. A half is left open only when the `BuildHalf` was forgotten
(`mem::forget`) or its drop found the graph borrowed by a frame outside `run_build_half`.
`begin`, the fan-out, `release_room`, `deactivate` and `unmount` end a half they find open as
one that unwound, before anything else, and report it with an error event. None of them runs
inside a live half: the drain runs the fan-out before a pop, the reconcile deactivates and
unmounts after the half, `BuildOwner::reclaim` runs between frames, and a first build ends each
half before it pushes the children (`a_build_half_left_open_is_ended_as_a_half_that_unwound`).
`read`, `look_up`, `mark` and `release` leave it as it is: they can run inside a live half, and
what they write the later end reads correctly. A read or a lookup made with no half
open, or through a sink that names another element than the half's reader, records nothing, as
`peek` does (`a_read_with_no_half_open_records_nothing`).

**A read is an edge from the read on.** `read` and `look_up` find the edge of this reader and
this source, or add it, under the one borrow of the graph the read takes:

1. The edge at `cursor`, after the tombstones there, when it names the source.
2. Else the edge at `found`, when it names the source: a read of the source just read.
3. Else the edge at the source's `hint`, accepted only when the edge there names this reader and
   this source. A free place names `SourceAt::FREE`, a tombstone `SourceAt::RELEASED`, and a
   place past the end of the arena is no edge, so a hint left by another reader, by a dropped
   edge or by `release_room` matches nothing, and no stamp has to say which half wrote it. A
   hint this reader left in an earlier build is its edge. When the hint misses and `Half::last`
   is `None`, the ledger walks the reader's list once, sets `hint` on the source of every edge
   to that edge, `Half::absent` to its `ABSENT` edge and `Half::last` to its last edge, and tries
   the hint again. After the walk a miss proves that the reader has no edge to the source.
4. Else a new edge, added after `Half::last` on the reader's list (as its first edge, in the
   element table, when `last` names none) and at the end of the source's list. `Half::last`
   then names it.

Whatever step answers, the read sets the source's `hint` and `Half::found` to its edge, one
store on the source the read already writes (`read`, and `seen` below). The half's first read of
an edge, the one that pushes onto `touched`, moves `cursor` to the edge after it, and sets
`Half::relink` when the edge was not the one at `cursor`; a later read of that edge in the half
moves neither.

A lookup that found no provider searches for the reader's `ABSENT` edge by the same steps, with
`Half::absent` where a source has its `hint`. Its new edge joins the reader's list alone, after
`Half::last`, and `Half::absent` and `Half::last` then name it.

Step 1 or 2 is all a build that reads what its last build read, in that order, takes. A source
read again after others in the same half is found by step 3 at the hint its first read of the
half set, with no walk, so a build that reads A, B, A takes no walk once its list is A, B, and
neither does the `depend_on_fields` that closes on its provider after its closure read another
source (`a_source_read_again_after_another_takes_no_walk`). A reader holds one edge a source in
any order (`a_reader_that_read_out_of_order_keeps_one_edge_a_source`). The walk is taken by a
half that reads a source it has no edge to, or whose first read of an edge finds neither that
edge at `cursor` nor its hint, which another reader's read of the source since replaced.

What the read then writes depends on who reads:

- **A build's read** (`build`, the `provide` that opens it (ADR-0322 §5), and a render
  element's `create_render_object` and `update_render_object`). The first one of the half on an
  edge pushes what the edge held (`build`, `seen`, the build bit of `looked`) onto `touched`,
  sets `in_half`, and replaces them: `build` is the fields read, the build bit is set when the
  entry is `look_up`, and `seen` is the source's `marks`. An edge that keeps a `lifecycle` field
  or lookup keeps its own `seen`, which is never the larger: that read is older. A later read
  of the half adds its fields. A new edge pushes an entry that held nothing.
- **A hook's lookup** (inside a hook window) adds its fields to `lifecycle` and sets the
  lifecycle bit of `looked`. A new edge takes the source's `marks` as its `seen`; an edge that
  stood keeps its own. It touches nothing of the build's and pushes nothing onto `touched`.
- Both add the fields to the source's `read`.

A `seen` is never above its source's `marks`: it is taken from them, they only grow inside a
window, and the fan-out zeroes both.

A signal read names `FieldSet::ALL`. A read of a model that asked for no field (`Model::read`
whose closure calls no `Fields::get`) records nothing: no write changes what it returned.

`look_up` is called when the provider answers, before the caller's closure runs, with the
source that provider answered and the fields the call names. `depend_on_fields`, whose closure
names them, calls it again when the closure returns or unwinds. The lookup is a dependency
without them: what it finds depends on where the reader stands, so the edge stands while its
reader's latest build looked the source up (`Lookups::BUILD`), also when that build read no
field of it, as `depend_on_fields(|_| ..)` and a caller that uses only the `Option` do. The mask
this replaces could not name "no field" and followed every field
(`view/inherited.rs:178-190`); a lookup that reads none is now woken by no field and by every
change of what the lookup finds (§3).

For a signal or a model, no mark can fall between the loan of the value and the read's record:
a write to a source inside its own read is `SignalError::Reentrant`, and a read that records
runs only while its element's build is armed, when every write is refused (ADR-0074 §5.2).

**A read in a lifecycle hook.** Four calls of a state receive a context before the build is
armed, and can read: `create_state`, `init_state`, `apply_view` and `did_change_dependencies`.
`did_update_view` and `activate` receive none. `apply_view` receives the `BuildContext` that
`provide` and `build` receive, so the type of the context does not tell a hook's read from a
build's. The two routines that run these calls do, `start_state` and `armed_state_hook`
(`element/behavior.rs`): each holds a `HookWindow` for the call, in place of the tag they put
today on the records a hook pushed. A read made inside the window is a hook's. A render
element's `create_render_object` and `update_render_object` are its build and run outside a
window: their lookups are build reads, as today.

A hook's read is recorded by what a wake can do for it. A hook's lookup is a
`Lookups::LIFECYCLE` lookup with its `lifecycle` fields: a change runs
`did_change_dependencies`, the hook that reads again. A hook's read of a signal or a model
returns the value and records nothing, as `peek` does (`Reactive`'s read entry returns when
`in_hook` is set, before it borrows the graph, and passes `in_hook` to `look_up` as `hook`):
no hook runs again for a signal, so the wake would be a build that reads nothing new. This is
the last rule of ADR-0074 §5.2 (`a_signal_read_in_a_lifecycle_hook_subscribes_nothing`); `main`
reaches it by subscribing at the read and forgetting at the build that follows.

A `create_state` or `init_state` that unwound closes its window like one that returned, so what
it looked up stays a hook's lookup until the element is deactivated, where `main` leaves it as a
read of the build that the next build forgets. The element is woken by a change of what the
failed call looked up, and the build that wake causes creates the state again
(`a_first_state_that_unwound_keeps_its_lookups_as_a_hooks`).

**The end of a build half** is `Ledger::end(completed)`, in one place for every kind of source:

- **Completed.** One walk of the reader's list. An edge with `in_half` keeps what the build
  wrote. An edge the build did not read loses `build` and the build bit of `looked`, and is
  dropped when no `lifecycle` field and no lookup is left. A tombstone is freed. A half whose
  `relink` is set links the reader's list again on the way: the edges the build read, in the order
  of `touched`, then the others that stay, so the next build that reads in this order finds
  each edge at its cursor (`a_reader_that_changed_its_read_order_finds_its_edges_in_order_again`).
  The list is the reader's alone: no source's order moves.
- **Unwound, or recovered with an `ErrorView`.** The half says nothing about what the element
  reads: each entry of `touched` gives back what it took, added to what the build wrote
  (`build` and the build bit joined, and the earlier `seen` back where the edge held a field
  or a lookup before). Nothing is reset and nothing dropped.
- Both clear `in_half` through `touched` and empty it. `touched` keeps its room and holds at
  most the edges of one reader.

**The half of a reader with no edge** (`Half::first`), as the first build of every element is,
needs none of this: each edge it holds is one it added, in the order of its reads. A read adds its
fields to the edge, whose `seen` is the source's `marks` at the edge's first read; nothing is
pushed onto `touched`, `in_half` and `cursor` stay as they are, and the end does nothing, completed
or not. An edge whose source was released inside such a half stays a tombstone until the reader's
next build or its unmount (`a_first_build_records_one_edge_a_source_and_what_it_read_before_a_mark`).

Dropping an edge takes it off its source's list, lowers `Source::readers`, and empties
`Source::read` when that reaches zero.

An edge of a signal or a model ends when its reader completes a build that does not read it, when
the reader unmounts, or when the source is released. An edge with a lookup, with its `lifecycle`
fields, also ends when its reader is deactivated (`Ledger::deactivate`): what the reader finds
depends on where it stands next. The element remembers that its deactivation ended one (a flag
of its `ElementCore`, dropped with the element), and its activation takes the flag:
`did_change_dependencies` runs before the build that follows
(`a_reader_activated_again_runs_did_change_dependencies`). `InheritedDependencies::inactive`,
the hash set that holds this on `main`, goes with its ledger. A signal or model edge stands
through a deactivation. Its reader, woken while inactive, cannot build: the absorb has set its
dirty flag, the pop drops the entry of an element that cannot build
(`owner/build_owner/build_pass.rs:513-517`), and its activation schedules a dirty element
(`tree/element_tree/activation.rs:33-50`), as it does for an inbox id today
(`a_reader_woken_while_inactive_builds_when_it_is_activated`).

**Where the kind of source decides.** What a reader finds from a publishing element depends on
where the reader stands, and a state has a hook, `did_change_dependencies`, which reads it
again. That one reason decides in four places, and no field of `Source` records the kind: the
caller's entry does (`look_up` for a publishing element, `read` for a signal or a model), and
the edge carries it as `looked`, which only `look_up` sets.

- Inside a hook window `look_up` records and `read` does not.
- `look_up` holds the edge by its lookup, whatever fields it read; `read` leaves an edge that
  stands by its fields.
- `Ledger::deactivate` ends the edges whose `looked` is not empty, and a change of what an
  element publishes wakes the readers below it that hold one (`looks_up_a_provider`, §3).
- The fan-out gives a reader woken through an edge whose `looked` is not empty
  `DependencyChange` and a pending `did_change_dependencies`, and any other `SignalChange`.

`mark`, the search of a read and the end of a half do not ask.

**A source's readers stand in the order each first read it**, and an edge its reader reads again
keeps its place. The fan-out wakes them in that order, which is the order peers of one depth
build in, and `Reactive::readers_of` lists them in it. This is the inherited registry's rule. It
reverses the signal registry's, where the order of peers depends on which of them last built
alone: an order that follows from the history of rebuilds, not from the tree or from the code.
Keeping the place costs no write to the source's list when a reader builds.
`changing_read_sets_preserves_peer_rebuild_order` asserts the old rule (the reader that built
goes last); it keeps its name and is rewritten to assert that the peers build in their first
order after every round.

**A write** marks its source and schedules nobody:

```rust
enum Marked {
    /// No read names a written field: nothing is pending.
    Unread,
    /// The source is on the dirty list. `fresh`: this mark put its slot there.
    Pending { fresh: bool },
}

impl Ledger {
    /// `fields` of `source` changed.
    fn mark(&mut self, source: SourceAt, fields: FieldSet) -> Marked {
        let entry = &mut self.sources[source];
        if !entry.read.intersects(fields) {
            return Marked::Unread;
        }
        entry.dirty |= fields;
        entry.marks = entry.marks.saturating_add(1);
        let fresh = !entry.listed;
        if fresh {
            entry.listed = true;
            self.dirty.push(source);
        }
        Marked::Pending { fresh }
    }
}
```

A write that changed nothing (an equal `set_if_changed`, a provider with no changed field) does
not call it. A write no read names stores its value and does nothing else: no frame, no move of
the build premise, no pending build work, as an empty batch does today
(`a_write_nobody_reads_asks_for_no_frame`, `a_field_write_no_reader_names_asks_for_no_frame`).
`Source::read` is exact for a signal, whose every edge names `ALL` and whose set empties with
its last reader (`a_write_after_the_last_reader_left_asks_for_no_frame`). For a model or a
publishing element it may name a field whose last reader left while another field is still
read: the first write to that field asks for one frame in which nobody builds, that fan-out
makes the set exact, and the next write asks for none
(`a_field_whose_last_reader_left_costs_one_frame_and_then_none`). The dirty list holds a slot
once and keeps its room.

A mark that returned `Pending` is accepted build input, and it is admitted the way
`schedule_build_for` admits an element on the owner thread
(`owner/build_owner.rs:520-535`, `owner/element_owner.rs:422-440`): the build premise moves, and
the frame is asked for when the work is fresh. The graph keeps one handle for this, the inbox
and the frame hook that `ExternalBuildScheduler` holds, with one method and no `schedule`:

```rust
/// The inbox and the frame hook of one build owner.
pub(crate) struct BuildAdmission { /* Arc<ExternalBuildInbox>, Option<Arc<dyn Fn() + Send + Sync>> */ }

impl BuildAdmission {
    /// Build input was accepted on the owner thread: the premise moves, and a frame is asked
    /// for when `fresh` or when a wake is still owed.
    pub(crate) fn admitted(&self, fresh: bool);
}
```

`ExternalBuildScheduler` holds a `BuildAdmission` and keeps its `schedule`, for `RebuildHandle`
and for requests from other threads, whose `UiCommand::SignalWrite` runs on the owner thread and
ends in the same `mark`. `Inner::scheduler` becomes the `BuildAdmission` alone. A signal or model
write passes `fresh` to `admitted`, as a schedule passes whether its element was newly queued: a
burst of writes to one source asks once. A provider marks through
`ElementOwner::mark_published`, which follows the pass's `FrameWake` as
`ElementOwner::schedule_build_for` does: asked now outside a pass, owed to the end of the pass
inside one. Whether a wake is owed stays in one place, `WakeLedger::owed` behind the inbox's
`current_wake` lock (`owner/external_build_inbox.rs:36-39`), and the ledger keeps no copy of it.

So a write copies no reader, hashes no reader and no source, and takes no lock that depends on
its readers. The locks it takes, and the two hash sets of thread ids a frame request consults,
are the frame request's (`ExternalBuildInbox::request_frame_if_needed`,
`owner/external_build_inbox.rs:364-419`), as an owner-thread `schedule_build_for` outside a pass
takes them today:

- a mark that is fresh, which asks for a frame, takes the inbox's two wake locks around the
  hook: `current_wake` twice and `wake_state` three times;
- a later mark of the turn takes `current_wake` once, to learn whether a wake is still owed;
- a mark where no frame hook is installed, and a provider's mark inside a pass, take none.

**The fan-out** is the first step of the drain's absorb (`BuildOwner::absorb_mid_drain_inbox`),
which already runs before every pop. `Ledger::fan_out` takes each slot off the dirty list in the
order listed and clears `listed`. A slot that is clean is skipped. Otherwise it walks the
source's edges once:

- an edge whose fields meet `dirty` and whose `seen` is below `marks` wakes its reader, and so
  does every edge whose fields meet `dirty` when `marks` is saturated;
- a `seen` that is not zero goes back to zero, and the fields of every edge are gathered into
  `read`;
- then `dirty` and `marks` are cleared.

`marks` and `seen` are the one thing the deferred walk needs: they tell a reader that read before
a mark from one that read after it, inside one window, from a source's first mark to its fan-out.
Outside a window both are zero. A window is short: it opens at a mark and closes before the next
pop of a drain. Every read is an edge when the walk runs, since a read is one from the read on
and the fan-out runs with no half open.

Waking a reader appends it, with `SignalChange` or `DependencyChange`, to `landed_builds`, the
kept buffer the absorb then fills with the inbox's ids, under the one borrow the fan-out holds.
The absorb's loop runs over that buffer with no borrow of the graph, and a woken element goes
through the routine an inbox id goes through: `mark_needs_build`, its reasons merged (a reader
woken through two sources stands in the buffer twice, as an id that landed twice does), its
depth read from the node the routine already touches, and the re-entry budget for an element
that built in this drain. The fan-out's entries stand first in the buffer, and the absorb knows
their count from the buffer's length before it takes the inbox. For one of them that carries
`DependencyChange` the loop also notes the pending `did_change_dependencies`
(`ElementOwner::note_dependency_change`), before it asks the budget, so a reader the budget
turns away to the next frame keeps its hook. The edge carries no depth, so a reader moved by a
`GlobalKey` is queued where it stands.

**The order a woken reader builds in.** The depth orders the queue first, so no reader builds
before an ancestor, and elements of one depth build in the order each was first queued
(`owner/dirty_queue.rs:10-24`). A woken reader is queued by the fan-out: after every element
queued before that absorb, by source in the order the sources were first marked, inside a source
in the order its readers first read it, and before the inbox ids the same absorb takes. On
`main` a provider's dependents are queued where the provider changes
(`element/provided.rs:311-312`, `element/behavior.rs:1606`), and a signal's readers pass through
the inbox among the ids other requests put there, in the order of arrival
(`owner/external_build_inbox.rs:91-119`). So the place of a woken reader among peers of its
depth changes in these cases:

- A dependent of an element that publishes through `provide` is queued after what was queued
  between the change and the fan-out. Such an element marks in its own build half, and its
  reconcile queues its children after that (`tree/id_reconcile.rs:467-478`), so a dependent that
  is its own child builds first among its siblings today; it builds at its place in child order
  when the reconcile queued it too, and after the siblings the reconcile queued when it did not
  (`a_provide_change_builds_its_dependents_after_the_siblings_its_reconcile_queued`). When the
  same build changed the set of types the element publishes, its dependents build in the tree
  order the scope refresh queues readers in, not ahead of them. An `InheritedView` marks in its
  parent's reconcile (`element/behavior.rs:1584-1607`) and has one child: the fan-out runs
  before the provider's own pop, as the notification does today, and no order moves. A provider
  of either kind changed outside a drain has its dependents queued behind what the rest of the
  turn scheduled.
- A signal's readers are queued ahead of the inbox ids of the same absorb, where today each
  stands among them by the time of its write
  (`a_signals_readers_build_ahead_of_the_inbox_ids_of_their_absorb`), and the readers of two
  sources by the order the sources were first marked
  (`the_readers_of_two_sources_build_in_the_order_the_sources_were_marked`).
- Readers of one signal keep the order of their first reads, where today the one that last
  built alone goes last ("A source's readers stand in the order each first read it").

**What the next absorb takes has one predicate.** `BuildOwner::has_unabsorbed_work` answers for
the inbox and the dirty list, and the three places that ask `ExternalBuildInbox::has_pending`
today ask it instead: `has_dirty_elements` (`owner/build_owner.rs:649-661`, the gate of the
binding's frame and of the layout builder), the drain's early return
(`owner/build_owner/build_pass.rs:171-175`) and the build after a frame's disposals
(`owner/build_owner/inactive_elements.rs:132`). `has_pending` keeps no other caller outside the
inbox, so a question about pending work cannot count the inbox and miss a mark.

The public queries about queued work answer about ids, and a mark is not an id until the absorb
that follows it. Their docs say which of them shows a mark:

- `dirty_count` and `pending_external_builds` count queued ids. After a provider's or a
  signal's change and before a drain they count none of its readers.
- `ElementOwner::has_pending_dependency_change` is set by the absorb for an entry of the
  fan-out, not where the provider changed.
- `pending_rebuild_reasons(element)` keeps its contract, that `None` means no rebuild is
  pending: beside the queue and the inbox it walks the element's edges and adds the reason of
  each one a listed source would wake
  (`a_reader_of_a_marked_source_reports_its_pending_reason`).

A test that means "this element will build" or "will not" drives a drain and counts builds and
hook runs. `has_dirty_elements` answers for "a frame is needed", which a mark no edge reads any
more can make true for one fan-out.

**A value is lent shared to reads and alone to a write.** A read clones the source's `Rc` out of
the graph's borrow and takes `try_borrow`; a write takes `try_borrow_mut`. A read inside a read
of the same source succeeds, which two fields of one model need. A write inside a read, or
anything inside a write, of the same source is `SignalError::Reentrant`, as today. A source
released while lent leaves the arena at once, and its value drops when the loan ends, under the
containment a replaced value has.

### §2 A model is one source whose fields are its bits

```rust
// flui_foundation::read_scope
pub trait Observable: Sized + 'static {
    /// The fields whose values differ between `self` and `old`.
    fn changed_fields(&self, old: &Self) -> FieldMask<Self>;
}

/// How a `T` is reached in a source's value with the value's type erased: the fields a read
/// through it names, the accessor, and the type it expects. Private to `read_scope`.
struct Projection<T: 'static> {
    fields: FieldSet,
    get: fn(&dyn Any) -> Option<&T>,
    expected: fn() -> &'static str,   // `type_name` of `T` for a signal, of `M` for a field
}

/// One field of `M`: its bit and how to reach it. Made by the derive.
pub struct FieldOf<M: 'static, T: 'static> {
    /* fn(&M) -> &T, fn(&mut M) -> &mut T, Projection<T> */
}
impl<M, T> FieldOf<M, T> {
    pub const fn mask(&self) -> FieldMask<M>;
    /// For the derive: the field's index, its two accessors, and the erased one,
    /// `|any| any.downcast_ref::<M>().map(|model| &model.field)`.
    #[doc(hidden)]
    pub const fn new(
        index: u32,
        get: fn(&M) -> &T,
        get_mut: fn(&mut M) -> &mut T,
        erased: fn(&dyn Any) -> Option<&T>,
    ) -> Self;
}

/// A `Copy` handle to a model in a reactive graph. `!Send`. 12 bytes.
pub struct Model<M: Observable> { /* SignalSlot */ }
impl<M: Observable> Model<M> {
    pub fn field<T>(self, field: &'static FieldOf<M, T>) -> Field<M, T>;
    /// Reads the fields `f` asks for; the reader depends on those.
    pub fn read<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&Fields<'_, M>) -> R) -> R;
    /// Reads the whole value; the reader depends on every field.
    pub fn with<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&M) -> R) -> R;
    pub fn peek<R>(self, graph: &dyn ReadGraph, f: impl FnMut(&M) -> R) -> Result<R, SignalError>;
    /// The form that crosses a thread, as `Signal::detach` gives a `SignalSender`.
    pub const fn detach(self) -> ModelSender<M>;
    // try_read, try_with: the `Result` forms, as on `Signal`
}

/// The `Send + Sync` form of a `Model`: the slot, and nothing to read or write with. 12 bytes.
pub struct ModelSender<M: Observable> { /* SignalSlot */ }
impl<M: Observable> ModelSender<M> {
    pub const fn attach(self) -> Model<M>;
    pub const fn slot(self) -> SignalSlot;
}

/// One field of one model. `Copy`, `!Send`, at most 24 bytes.
pub struct Field<M: Observable, T: 'static> { /* Model<M>, &'static FieldOf<M, T> */ }
// get, with, try_get, try_with, peek: as on `Signal<T>`; the reader depends on this field

/// Something to read a `T` from: a signal, a field, later a derived value. No write.
/// `Copy`, `!Send`, at most 24 bytes.
pub struct ReadSignal<T: 'static> { /* SignalSlot, &'static Projection<T> */ }
impl<T> From<Signal<T>> for ReadSignal<T> { .. }
impl<M: Observable, T> From<Field<M, T>> for ReadSignal<T> { .. }
// get, with, try_get, try_with

/// A value whose fields are reached through `FieldOf` alone; it notes each one asked for.
pub struct Fields<'a, M> { .. }
impl<'a, M> Fields<'a, M> { pub fn get<T>(&self, field: &FieldOf<M, T>) -> &'a T; }
```

A `ReadSignal<T>` does not name the model, so it reads through a `Projection<T>`: it lends the
source's value as `&dyn Any` (`ReadGraph::read_erased`), calls `get`, and records
`Projection::fields`. A field's projection is the one inside its `FieldOf`, which is `'static`
because the derive's constant is. A signal's names `ALL` and downcasts to `T`; it is an
associated constant of reference type on a private generic type,
`Whole::<T>::PROJECTION: &'static Projection<T>`, whose initializer names a generic function and
no closure, so one exists for every `T`. A `get` that answers `None` meets a live slot of
another type, and the read is refused as `SignalError::TypeMismatch` with the type the projection
expects, the model's for a field and `T`'s for a signal, as ADR-0085 §2 refuses a `Signal<T>`
(`a_read_signal_of_another_type_names_the_type_it_expected`); `Released` stays the answer for a
handle whose slot is gone.

`#[derive(Observable)]` (`flui-macros`) takes a non-generic struct with named fields, at most 64,
and writes:

- `pub const FIELD_<NAME>: &'static FieldOf<Self, T>` per field, at the field's visibility, bits
  in declaration order. A 65th field is a compile error at that field;
- `impl Observable`, whose `changed_fields` compares each field with `!=`. A field that is not
  `PartialEq` is a compile error at the field, unless it carries `#[observable(uncompared)]`,
  which counts it as changed in every comparison
  (`an_uncompared_field_counts_as_changed_in_every_comparison`);
- a trait `<Type>Fields`, at the struct's visibility and implemented for `Model<Type>`, with
  one method per field: `fn name(self) -> Field<Type, String>`, which is
  `self.field(Type::FIELD_NAME)`.

Two kinds of field have their constant alone and no method. A field less visible than its
struct, since a trait's methods are as visible as the trait
(`a_field_less_visible_than_its_struct_has_its_constant_alone`). And a field whose name
`Model<Type>` already answers as a method, which the accessor would shadow or make ambiguous.
The rule: every inherent method of `Model`, and every method with a receiver of every trait
`Model` implements and of the blanket traits every `'static` type implements. Today that is the
inherent `field`, `read`, `with`, `peek`, `detach`, `try_read` and `try_with`; `set`, `update`
and `set_if_changed` of `ModelWriteExt`; `same` of `ViewValue` (`view/equal.rs:40`, in
`flui_view::prelude`), which a by-value accessor would shadow for every module that imports
both; `clone` and `clone_from` of `Clone`, `eq` and `ne` of `PartialEq`, `hash` of `Hash`,
`fmt` of `Debug`; and `into`, `try_into`, `borrow`, `borrow_mut`, `to_owned`, `clone_into` and
`type_id` of `Into`, `TryInto`, `Borrow`, `BorrowMut`, `ToOwned` and `Any`. The list is one
constant of `flui-macros`, and the change that gives `Model` another trait or inherent method
adds its methods to it (`a_field_named_as_a_method_of_its_model_has_its_constant_alone` derives
a struct of every name on it, imports `flui_view::prelude` and `<Type>Fields`, and calls each
method by its own meaning).

The write side is `flui-view`'s, sealed like `SignalWriteExt` and taking the same `WriteTarget`
(ADR-0086):

```rust
pub trait FieldWriteExt<T: 'static>: Copy + sealed::Sealed {       // for Field<M, T>
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<(), SignalError>;
    fn update<W: WriteTarget + ?Sized, R>(self, w: &W, f: impl FnMut(&mut T) -> R)
        -> Result<R, SignalError>;
    fn set_if_changed<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<bool, SignalError>
    where T: PartialEq;
}

pub trait ModelWriteExt<M: Observable>: Copy + sealed::Sealed {    // for Model<M>
    /// Replaces the value and marks every field.
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: M) -> Result<(), SignalError>;
    /// Replaces the value and marks `value.changed_fields(old)`, which it returns.
    fn set_if_changed<W: WriteTarget + ?Sized>(self, w: &W, value: M)
        -> Result<FieldMask<M>, SignalError>;
    /// Marks the fields `f` borrowed mutably.
    fn update<W: WriteTarget + ?Sized, R>(self, w: &W, f: impl FnMut(&mut Tracked<'_, M>) -> R)
        -> Result<R, SignalError>;
}

/// A model under a write: `Deref<Target = M>`, and no `DerefMut`.
pub struct Tracked<'a, M> { .. }
impl<M> Tracked<'_, M> {
    pub fn get_mut<T>(&mut self, field: &FieldOf<M, T>) -> &mut T;   // marks the field
    pub fn set<T>(&mut self, field: &FieldOf<M, T>, value: T);       // marks the field
}
```

The rules:

- **A field read is a dependency on that field.** `Field::get` records the field's bit. Inside
  `Model::read` the only way to a field is `Fields::get`, which records it. `Model::with` hands
  out `&M` and records `ALL`.
- **A field write marks that field.** `Tracked` gives a mutable borrow only through a `FieldOf`,
  so no field changes unmarked. `set` and `update` mark whether the value is equal or not;
  `set_if_changed` is the form that compares (ADR-0074 §5.7). A write of several fields in one
  `ModelWriteExt::update` is one mark.
- **`Signal<T>` is a source read and written whole.** Its type, its methods and
  `SignalWriteExt` stay; its reads record `ALL` and its writes mark `ALL`.
- **A model is created where a signal is**: `ctx.model(value)` in `create_state`, owned by the
  element and released with it, with the `try_` and `Reactive` forms a signal has.
  `SignalError::CreatedDuringBuild` and `WrittenDuringBuild` apply unchanged.
- **A field that is a struct is one bit.** A model inside a model is a `Model<Inner>` field: a
  `Copy` handle with its own source. A row of a list is its own `Model` or `Signal`
  (ADR-0074 §5.6), not a keyed path inside one.
- **A widget input is `impl Into<ReadSignal<T>>`.** The widget reads it in `build` and has no
  way to write it. `Model`, `Field` and `ReadSignal` are `ViewValue` (ADR-0448 §2), compared as
  `Signal` is by slot: a `Model` by its slot, a `Field` and a `ReadSignal` by the slot and the
  fields the projection names, a field's bit or `ALL` for a signal. Neither compares the
  address of a `FieldOf`, of a `Projection` or of a function, which a `const` of reference type
  does not keep the same across crates. An input that compared wrong would build its widget on
  every build of the parent, or never update it
  (`a_field_and_a_read_signal_compare_by_slot_and_field`: the same field made twice is equal,
  another field of the model and the same field of another model are not, and a widget given
  the same field again is not built).
- **A model crosses a thread as its `ModelSender`.** `Model`, `Field` and `ReadSignal` are
  `!Send`. The door is the one a signal has, with the same reach:
  `UiCommandSender::send_model_write<M: Observable>(target: ModelSender<M>, apply: impl
  FnMut(Model<M>, &mut EventContext<'_>) + Send + 'static)` beside `send_signal_write`
  (`crates/flui-runtime/src/ui_runtime/commands.rs:377-386`), private to `flui-runtime` as that
  one is until the runtime vends both. It sends the same `UiCommand::SignalWrite`, addressed by
  the sender's slot, and `apply` receives the model attached on the owner thread and names the
  field there: `model.name().set(ctx, value)`
  (`a_field_written_from_a_worker_marks_that_field_alone`).

The form of ADR-0074 §5.6, as an application author writes it. `Greeting` and `SaveButton` are
the application's own views:

```rust
#[derive(Default, Observable)]
struct Form { name: String, email: String, agree: bool }

struct FormState { form: Model<Form> }

impl StatefulView for FormPage {
    type State = FormState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> FormState {
        FormState { form: ctx.model(Form::default()) }      // one source, one allocation
    }
}

impl ViewState<FormPage> for FormState {
    // Reads nothing, so no write to the form builds the page again.
    fn build(&self, _view: &FormPage, _ctx: &dyn BuildContext) -> impl IntoView {
        let form = self.form;
        Column::new((
            Greeting { name: form.name().into() },          // a `ReadSignal<String>` input
            RawButton::new(Text::new("I agree"))
                .on_pressed(move |ctx| form.agree().set(ctx, true)),
            SaveButton { form },
        ))
    }
}

impl StatelessView for SaveButton {
    // One edge. It names `name`, and `agree` once `name` is not empty: `&&` does not read its
    // right side before that, and a write to `agree` then changes nothing this build returned.
    // A write to `email` never builds it.
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let ready = self.form.read(ctx, |form| {
            !form.get(Form::FIELD_NAME).is_empty() && *form.get(Form::FIELD_AGREE)
        });
        Opacity::new(if ready { 1.0 } else { 0.4 }).child(Text::new("Save"))
    }
}
```

### §3 An element that publishes is a source found by position

An `InheritedView`'s element, and an element that publishes through `provide` (ADR-0322 §5),
takes a `Source` slot with no value when it first publishes and releases it when it unmounts.
`Reactive::publishing_source(element)` mints it, for an `InheritedView` at its first build and
for another element inside the first `provide` that stages a value. That `provide` runs with the
build armed, and the mint is allowed there: `SignalError::CreatedDuringBuild` refuses the slots
user code asks for (`try_signal_owned_by`, `ctx.signal`, `ctx.model`), and this one is the
framework's (`the_first_provide_of_an_element_mints_its_source_in_the_armed_build`). The element
keeps the slot, and its accessor answers a lookup with the value, the source and, where the
element keeps one bit per published type, that bit (`ProvidedRef`). The lookup itself is
unchanged: the nearest provider of a type is found in the node's inherited scope.

- **A provider that changed marks its source.** `InheritedBehavior::on_view_updated` computes
  `changed_fields` with no borrow of the graph held, then calls `ElementOwner::mark_published`
  with it, and `Publication::publish` with the bits of the values that changed.
  `ElementOwner::notify_dependents` is deleted. The dependents are woken by the fan-out before
  the next pop, which is before any of them that existed builds: they stand below the provider.
  One that mounts in the same pop reads the new value inside the window and is not woken.
  A dependent is queued at that fan-out and not where the provider changed, which moves a
  dependent of a `provide` among its peers as §1 says under "The order a woken reader builds
  in".
- **A lookup that finds no provider** is an edge whose source is `SourceAt::ABSENT`, on the
  reader's list alone (ADR-0187), with a lookup bit and no field. No mark reaches it;
  deactivation and the refresh of a subtree's scope treat it as they treat any edge with a
  lookup.
- **A lookup that reads no field** of the provider it found is an edge with no field (§1). It
  arises for an inherited view's data, whose fields the caller names; a lookup of a type an
  element publishes through `provide` records that type's bit whatever the caller asks
  (`context/live_build_context.rs:59-61`). No mark wakes its reader, and what moves the lookup
  does: an element above the reader that starts or stops publishing the type, through the
  refresh below, and the reader's own deactivation, through the flag of §1
  (`a_lookup_that_reads_no_field_is_woken_when_what_it_finds_moves`).
- **A change of the set of types an element publishes** wakes the readers below it that looked
  a provider up, since the provider a lookup finds may have moved.
  `BuildOwner::refresh_provided_scope` asks
  `Ledger::looks_up_a_provider(reader)` for each descendant where it asks `reads_inherited`
  today, and wakes it with `DependencyChange`. On `main` that question is "the element has a
  first edge"; in a list that also holds signal and model edges it is "an edge of the reader
  has a lookup", answered by a walk of the reader's edges that stops at the first one whose
  `looked` is not empty. The refresh costs its subtree's elements plus the edges walked, at
  most the edges of the subtree's readers, and a reader of signals alone is not woken
  (`a_scope_refresh_wakes_the_readers_that_looked_a_provider_up`).
- **A field of a provider's data is read through its `FieldOf`:**

```rust
// BuildContextExt, and the same on `RenderObjectContext`
fn depend_on<P: 'static, R>(&self, f: impl FnOnce(&P) -> R) -> Option<R>;         // every field
fn depend_on_field<P: InheritedView, T: 'static, R>(
    &self,
    field: &'static FieldOf<P::Data, T>,
    f: impl FnOnce(&T) -> R,
) -> Option<R>;
fn depend_on_fields<P: InheritedView, R>(
    &self,
    f: impl FnOnce(&Fields<'_, P::Data>) -> R,
) -> Option<R>;
```

  `depend_on_field` hands `f` the field and nothing else. `depend_on_fields` resolves the
  provider once and hands out fields through `Fields::get`, for a value made of several
  (`MediaQuery::padding_of`). A `FieldOf` of another data type does not compile. No form reads a
  field without naming it, so the empty mask of `main`, which read the whole value and followed
  every field, has no successor: a caller that wants every field calls `depend_on`.
- **`InheritedData` is replaced by `Observable`.** `MediaQueryData` and `ThemeData` derive it;
  `InheritedView::changed_fields` keeps its signature and a provider writes it as
  `self.data().changed_fields(old.data())`. `field_mask_diff` and the `FieldMask`-typed
  `FIELD_*` constants are deleted with the trait.
- **The mapping decisions of ADR-0074 §5.5 are stated once, in §1:** the fields of a build stand
  until the element's next completed build (Flutter keeps them until the element is deactivated,
  `flutter/flutter@ae9b586f packages/flutter/lib/src/widgets/framework.dart:4826-4830`), the
  fields and the lookups of a lifecycle hook until the element is deactivated or unmounts, and
  a build that unwound keeps what it had.

### §4 Failure paths

- **User code never runs under the graph's borrow.** A read or a write closure runs on a lent
  value; `changed_fields`, `PartialEq` and `update_should_notify` run before `mark`; a replaced
  value drops after `mark`, under its own containment (ADR-0281). A write's trail entry
  (ADR-0496) and its `tracing` event are emitted after `mark`, with the count `Source::readers`
  keeps: the readers that hold an edge to the written source, whatever field each reads.
  `Ran::Write::readers` says so in its doc, which today says "how many elements read the
  signal". The fan-out runs no code but the ledger's: it appends to a kept buffer, and its
  events, with those of a half found open, are emitted after the last listed slot is cleared
  and the borrow is released.
- **A read whose closure panics** is recorded before the panic resumes, with the fields read so
  far, so a recovered build can be woken by a later write (ADR-0074 §5.3).
- **A write whose closure panics** commits what it changed: the value stays as the closure left
  it, the fields `Tracked` lent mutably (the whole value for `Signal::update`, the one field for
  `Field::update`) are marked, and the first panic resumes. `mark` is three stores and a push
  into kept room, so no panic can leave a part of the readers invalidated. `set_if_changed`
  whose comparison panics commits and marks nothing.
- **A mark after a read, before the next pop.** The application's error view runs inside the
  half of a build that read and then panicked; the tree observer, the build profile and a
  `tracing` subscriber run after the half, with the write guard down. A mark made in either
  place finds the read's edge already on the source's list, with the `seen` of its read, so the
  next fan-out wakes it
  (`a_write_between_a_read_and_the_next_pop_wakes_the_reader`). No rule about where the half
  ends holds this.
- **A half that does not reach its end.** `BuildHalf` ends it when it is dropped, so an unwind
  out of `run_build_half` leaves a half that unwound: what the build read is added to what the
  edges held. An unwind that began inside the ledger has released its borrow by then. A half
  stays open only when its `BuildHalf` was forgotten or its drop found the graph borrowed by a
  frame outside `run_build_half`. `begin`, the fan-out, `release_room`, `deactivate` and
  `unmount` end such a half as one that unwound, before anything else, and report it with an
  error event (§1), so no edge is moved or dropped while `touched` names it. No state is left
  that refuses a later frame.
- **A frame request that panics** is contained where it is today
  (`ExternalBuildInbox::request_frame_contained`): the source stays on the dirty list, the wake
  stays owed in the inbox, and the next mark or request retries it.
- **A reader or a source that leaves while a mark is pending.** An unmounted reader has no edge
  when the fan-out runs. A released source is cleared, all but `listed`, and its edges are
  tombstones on no source's list: the fan-out skips a listed slot that is clean and serves a
  source minted into the slot and marked since, whose list holds only the edges read from it,
  so a slot stands on the dirty list once however often it is released, minted and marked in
  one turn. A source released inside a half leaves the entries of `touched` pointing at
  tombstones, which the end of the half passes over. A graph that closes drops its dirty list
  with its sources, and a later write is `SignalError::OwnerClosed`.
- **A reader woken more than once** is one build: the drain merges the reasons. A reader that
  read after the last mark is not woken (`seen`), so a subtree mounted in the pop that wrote does
  not build twice. The count is the source's, not a field's: a reader that read a marked field
  inside a window, and whose source then takes a mark of a field it does not read, is woken once
  more than it needs.
- **The count of marks** is a `u32` that saturates. A source that takes `u32::MAX` marks between
  two fan-outs wakes every reader of the marked fields, seen or not: that many writes with no
  drain between them cost builds and lose none. No count is compared across a fan-out, which
  zeroes both sides, so nothing wraps.
- **Exhaustion.** A source slot whose generations are spent closes at its release (ADR-0313). An
  `EdgeAt` is a `u32` and `u32::MAX` ends a list; the ledger's existing `BUG:` invariant holds
  that a tree has fewer reads, which 48 bytes an edge puts at about 200 GB. A struct of more than
  64 fields does not derive. The dirty list is bounded by the source slots, `touched` by the
  edges of one reader, and a reader's tombstones by the edges it had.
- **Re-entrancy.** A read inside a read of one source succeeds. A write inside a read or a write
  of the same source is `SignalError::Reentrant`. A write while any element of the UI runtime
  builds is `WrittenDuringBuild` (ADR-0074 §5.2). A provider marks its source from its own
  update or its own `provide`, while no other element builds.
- **The absorb budget** holds as it does for inbox ids: a reader that built in this drain and is
  woken again spends it after its first re-entry, and a capped reader goes to the drain's
  leftover and the next frame.

### Targets

A test marked existing is on `main`; every other name is the test that holds its row. Counts are
held by `flui_testing::perf::Baselines` (ADR-0396), and instructions are counted by `perf.yml`
on request. A row that counts allocations or bytes is a test of a `perf` target, the one binary
of its crate that installs `flui_testing::heap::CountingAllocator` (`tests/perf.rs`), and it
asserts `CountingAllocator::is_installed()` first: in any other binary every count reads zero.

| Target | Bar | Held by |
|---|---|---|
| A write, for any number of readers | 0 allocations, and the same instructions at 6 readers and at 600 (`hold_scaling`'s 5%) | `perf_scaling_a_write_costs_the_same_for_any_number_of_readers` (`flui-view` `perf`) |
| A burst of writes | 1 000 writes to one source in one turn: 1 frame request, 1 build of its reader, 0 allocations | `a_thousand_writes_in_one_turn_ask_for_one_frame_and_build_once` (`flui-view` `perf`) |
| A write nobody reads | a signal no element reads, a signal whose last reader left, and a field of a model whose other fields are read: 0 frame requests, the build premise unmoved, no pending build work | `a_write_nobody_reads_asks_for_no_frame`, `a_write_after_the_last_reader_left_asks_for_no_frame`, `a_field_write_no_reader_names_asks_for_no_frame` |
| Fan-out to 600 readers, the "setting read by 3×200 cells" of ADR-0074 §8.1 | 1 200 elements built, as today; the change and its frame cost at most the instructions of one `setState` on the readers' parent; the bench's release median at most 1.00 of that variant's (1.06 on 2026-12-25) | `perf_a_signal_of_600_readers_costs_no_more_than_set_state_on_their_parent` (`flui-widgets` `perf`); `signals_rebuilds` |
| A build that reads what its last build read | 0 allocations; every first read of an edge in the half finds it at the cursor, a read again of the source just read finds it at the edge just read, no walk of the reader's list sets hints, and the half ends with one walk of the reader's edges and no relink | existing `rebuilding_element_with_unchanged_signal_dependencies_asks_the_heap_for_nothing` (`flui-view` `perf`); instructions of `perf_rebuilding_a_reader_of_eight_sources`; `a_build_in_the_order_of_its_last_takes_no_walk` (a unit test of the ledger, which counts the walks that set hints and the relinks) |
| A build that reads one source twice with another between, as a `depend_on_fields` whose closure reads another source does | the same as the row above from its second build on: no walk that sets hints and no relink | `a_source_read_again_after_another_takes_no_walk` (A, B, A, and `depend_on_fields` around a signal read, three builds, the walks and relinks counted) |
| A build that reads in another order | one edge a source; the half's instructions linear in edges plus reads; the next build in the new order takes no walk and no relink | `a_reader_that_read_out_of_order_keeps_one_edge_a_source`, `a_reader_that_changed_its_read_order_finds_its_edges_in_order_again` |
| Twenty fields of one model read by one element | 1 edge; the model is 1 allocation, a field none | `twenty_fields_of_one_model_are_one_edge_and_one_allocation` (`flui-view` `perf`) |
| The 20-field form, one keystroke | 4 elements built, as with twenty signals (ADR-0074 §8.1); the Save cell holds 1 edge where it held 20 | `perf_a_keystroke_in_a_form_of_twenty_fields_builds_its_field_and_its_reader` |
| Bytes a row that owns and reads its own signal adds to the ledger | Four mounts: 1 000 and 10 000 rows that each own and read a `Signal<()>`, and the same two sizes of rows that own and read nothing and whose state is as large. After `BuildOwner::reclaim` the live bytes of the first pair grow, from the small size to the large, by at most 124 a row more than those of the second, plus 8 for each element slot a row takes and the value's own allocation, which the test measures by making one: 48 an edge and 76 a source (64 in the arena, 4 of its generation, 8 of its owner's links). A table keyed by a row would exceed it. The difference of two sizes leaves out every room that does not grow with the rows | `ten_thousand_rows_keep_the_ledger_within_its_bytes` (`flui-view` `perf`); one changed row builds 2 elements: existing `perf_scaling_a_rebuild_of_one_element_costs_the_same_on_any_tree_size` |
| A release of a source whose reader reads many | the same instructions to unmount one row whose signal a totals element reads, when that element reads 100 rows and when it reads 10 000 (`hold_scaling`'s 5%); after the element's next build the ledger holds no tombstone | `perf_scaling_a_release_costs_the_same_whatever_else_its_readers_read` (`flui-view` `perf`) |
| A clean frame over 10 000 mounted readers | no element built, 0 allocations, and the same instructions over 100 readers and over 10 000 (`hold_scaling`'s 5%) | `perf_scaling_a_clean_frame_costs_the_same_over_any_number_of_readers`; the bench's idle row (4.14 µs in ADR-0074 §8.1) |
| Sizes | `Edge` at most 48 bytes, `Source` 64, `Touched` 24, `Model<M>` and `ModelSender<M>` 12, `Field<M, T>` 24, `ReadSignal<T>` 24 | a `const` assertion beside each type |
| A provider that changed | the work counts of the two existing scenarios equal their files | `perf_scaling_an_inherited_change_rebuilds_only_its_dependents`, `perf_scaling_a_published_value_change_rebuilds_only_its_readers` |
| Field reads of `MediaQuery` and `Theme` | every assertion of the two acceptance files holds; the one call that passes a mask (`media_query_fields.rs:93`) passes the field's `FieldOf` | `crates/flui-widgets/tests/media_query_fields.rs`, `crates/flui-material/tests/theme_fields.rs` |
| Code size | a read through `ReadSignal<T>` is compiled per value type, and a field adds its constant and two accessors: the gallery's size stays inside the `size` job's 2% | the `size` job on the branch |

### The forms and the records this decision replaces

Each replaced form goes with all of its users in the change that replaces it ("A replacement
finishes in its own change").

- **The two registries and the table of owners.** `InheritedDependencies`, `DependentRecord`,
  the drain's record buffer with the `records` argument of `run_build_half`, and the calls of
  `forget_build_reads`, `record_reads` and `drop_unread` in its three callers; `Membership`,
  `Node::element_readers`, `Inner::element_reads` and `Inner::previous_reads`, with the read set
  of `begin_element_build` and the `completed` argument of `end_element_build`;
  `Inner::owned_by_element`; `Inner::scheduler`, which becomes a `BuildAdmission`;
  `ElementOwner::notify_dependents`; the hash map `BuildOwner::dirty_reasons`; the three reads
  of `ExternalBuildInbox::has_pending` named in §1; and the tag `start_state` and
  `armed_state_hook` put on a hook's records (`lifecycle_sink_len`, `mark_lifecycle_records`),
  which becomes the `HookWindow`. `ReaderSink::subscribe` takes a second argument, in
  `flui-view`'s sinks and `flui-foundation`'s tests.
- **The callers that stay and are answered by the ledger.** `BuildOwner::refresh_provided_scope`
  (`Ledger::looks_up_a_provider` for `reads_inherited`, §3), `BuildOwner::reclaim`
  (`Ledger::release_room`) and `BuildOwner::inherited_dependents`, with its readers in
  `crates/flui-testing/src/widgets.rs`, `tests/inherited_dependency.rs` and
  `tests/provided_values.rs`.
- **Tests that keep their names and take another body.**
  `changing_read_sets_preserves_peer_rebuild_order` asserts the new order (§1).
  `the_ledger_of_reads_gives_back_the_page_that_left` drives the graph's ledger. The unit tests
  of `reactive/` that call `register_element_reader` or `begin_element_build`, or read the inbox
  after a write through `scheduled(&inbox)` (`reactive/mod.rs`, `reactive/writer.rs`), assert
  the same things through `Reactive::build_half`, `Ledger::read` and a fan-out, since a write no
  longer reaches the inbox. Three of them are pinned by records:
  `a_build_that_unwinds_keeps_its_previous_read_set` (ADR-0074 §5.5),
  `unmounting_an_element_releases_what_it_owned_and_its_reads` (ADR-0313) and
  `a_failing_wake_during_an_update_is_reported_not_unwound`
  (`crates/flui-view/ARCHITECTURE.md`).
  `release_prunes_owned_by_element_without_waiting_for_unmount` names the deleted table and
  goes with it; the new `releasing_an_owned_source_takes_it_off_its_owners_list` (Confirmation)
  holds what the deleted test held, through the owner's list of sources.
- **Tests that read queued ids after a provider's change**, which is no id before the absorb
  (§1). Four of `tests/inherited_dependency.rs` and one of
  `tests/lifecycle_panic_containment.rs` keep their names and drive a drain where they read
  `dirty_count` or `has_pending_dependency_change` after `tree.update(provider, ..)`:
  `inherited_update_notifies_dependents` and
  `dependents_that_come_after_others_left_follow_the_ones_that_stayed` count the builds and the
  `did_change_dependencies` runs of that drain (1 and 13);
  `a_provider_with_many_dependents_keeps_exactly_the_mounted_ones` counts them too.
  `unmounted_dependent_is_removed_from_provider_before_next_notification` and
  `a_deactivate_panic_is_contained_and_the_element_is_still_parked_inactive` assert an absence,
  which a count of zero before the absorb would pass for any ledger: each asserts that
  `inherited_dependents(provider)` does not list the element and that the drain runs neither
  its build nor its hook.
- **A test of a rule that has no successor.**
  `a_render_view_that_reads_one_field_follows_a_published_value`
  (`tests/provided_values.rs:1277-1311`) runs each provider with `FieldMask::NONE` too and
  expects the reader updated. It keeps its name and its two cases that name a field; the two
  with the empty mask go, since no form reads a field without naming it (§3), and its comment
  loses "and so is one that names no field, which follows them all".
- **`InheritedData`, `field_mask_diff`, the `FieldMask`-typed `FIELD_*` constants and
  `depend_on_field(mask, f)`.** In `flui-view`: the trait and its re-exports (`view/mod.rs`,
  `lib.rs` and its prelude), the 13 accessors and `depend_on_fields` of
  `environment/media_query.rs`, `RenderObjectContext::depend_on_field` (`view/render.rs:141`),
  and the tests `tests/provided_values.rs:1248` and `tests/derive_hygiene.rs`. In `flui-widgets`:
  `text/text.rs:301`, `overlay/placement.rs:83`, `app/widgets_app.rs:302-310` and
  `tests/media_query_fields.rs:93`. In `flui-material` (`crates/flui-material/src/`):
  `theme.rs:111-161`, `theme_data.rs:773` and `material.rs:214`. In `flui-sdk`:
  `tests/surface.rs:222-226`, which names the trait through the SDK's paths. In `flui-macros`:
  the derive, its docs in `src/lib.rs`, its rows in `README.md` and `ARCHITECTURE.md:138`.
- **Three compile-fail fixtures** go with what they held:
  `depend_on_field_takes_its_own_providers_mask`, `inherited_data_field_is_not_partial_eq` and
  `field_mask_erase_is_private`, whose rule moves to the three checks of §1.

**The clauses this record supersedes.** Each has its pair of header links, `Supersedes` here and
`Superseded-by` on the old record, and no other clause does:

- ADR-0074 §5.2, its first two bullets only (how a read is recorded and where reader sets are
  kept). The build-time refusals of §5.2 and its rule that a read outside build subscribes
  nothing stand.
- ADR-0074 §5.3, for how a write reaches its readers: the diagram, the first two bullets, the
  re-entrancy bullet for a read inside a read, and "durably enqueued as one batch" in the unwind
  bullet.
- ADR-0074 §5.5 in full.
- ADR-0074 §5.10 and §8.1, for the account of how readers are scheduled only, and the first
  Negative of §6. §5.1, §5.4, §5.6 to §5.9 and the guidance of §5.10 stand.
- ADR-0085 §2, for `ReaderSink::subscribe` and for the list of handles in `read_scope`, which
  gains `FieldSet`, `FieldMask`, `Observable`, `FieldOf`, `Model`, `ModelSender`, `Field`,
  `ReadSignal` and `Fields`. Its §4 is not accepted: §1 gives its phase-typed reader a place,
  and its marking rule and guards wait for the drivers of its §3.

These records and documents keep their decisions and name a replaced form, which the change
that replaces the form rewrites:

- ADR-0322 §5 (the values a `provide` replaced are dropped after "their dependents scheduled",
  which becomes after their source is marked; "`InheritedDependencies` in the build owner"),
  ADR-0187 (the ledger a missing lookup is an edge of), ADR-0448 §2 (the handles compared by
  identity gain three), and the passage of ADR-0085 §5 that measures `element_reads` and
  `owned_by_element`.
- `crates/flui-view/ARCHITECTURE.md` (the sections on the two registries and on field masks,
  and the passages that cite `changing_read_sets_preserves_peer_rebuild_order` and
  `a_failing_wake_during_an_update_is_reported_not_unwound`),
  `crates/flui-foundation/ARCHITECTURE.md` (`ReaderSink::subscribe`), the `flui-macros`
  documents above, `docs/gaps.md` (the bytes a dashboard row keeps in "the build owner's ledger
  of inherited reads", and the spare room of that ledger a memory-pressure notice gives back),
  and the fragments of `changelog.d/` that name the derive or `depend_on_field`.

### Consequences

- Good, because one structure and one rule set answer who reads a signal, a field and an
  inherited value, and the next kind of reader or source adds a variant.
- Good, because a mark is three stores and a push: no allocation, no copy of the readers, no
  hash of a reader, and nothing for a panic to interrupt.
- Good, because the three rules the registries disagree on each follow from one stated rule: the
  order of peers; a read that is visible to a write from the read on; and a hook's read, whose
  two answers follow from the one reason of "Where the kind of source decides" (§1).
- Good, because a read is handled once and is visible to a write from the read on: no record
  of each read is kept to be applied later, and no rule covers a mark made between a read and
  its apply. The scratch `touched` stays (below), owned by the ledger and given back entry by
  entry by an unwind; its room is bounded by the distinct edges of one reader, not by its reads.
- Good, because which element owns a source is recorded once, on the source, and `reactive/`
  holds no hash table: a row that owns and reads one signal costs 124 bytes of ledger and an
  element slot's 8, where today the table of owners alone adds an entry a row.
- Good, because a release costs its own edges: a reader of 10 000 sources that leave in one
  frame is 10 000 stores, where the form this ledger grew out of walks that reader's list for
  each.
- Good, because a model of twenty fields is one allocation and one source, and a reader of all
  twenty holds one edge.
- Good, because a field read and a field write are tied to their bit by `FieldOf`, where today
  13 accessors pair a mask with a closure by hand.
- Good, because a lookup that reads no field is a dependency on what the lookup finds and on no
  field, which a mask could not say.
- Good, because the catalogs can take `ReadSignal<T>` inputs that cannot write.
- Bad, because a write does not walk its readers, so the ledger carries what the deferred walk
  needs: `Source::read` for "does anybody read this field", and `marks` with `seen` for "did
  this reader read before the mark". Where a read is applied does not change that.
- Bad, because the end of a completed build half needs the fields this build read apart from
  those the last one read: `touched`, a scratch of one entry for each edge a build read, and one
  flag on the edge. A half that never ended would leave the flag set, which is why the half is
  a guard.
- Bad, because the edges of a released source stay as tombstones, 48 bytes each, until their
  reader next completes a build, is deactivated or unmounts, or until `release_room` runs. They
  follow from a reader's list linked one way and a release that costs its own edges, and would
  be the same with each read buffered (option 7).
- Bad, because a lookup of an inherited value now borrows the graph during the build, where
  today it pushes onto a buffer of the drain.
- Bad, because the order among peers of one depth changes in the cases §1 lists under "The order
  a woken reader builds in": readers of one signal build in the order each first read it, a
  signal's readers ahead of the inbox ids of their absorb, and a dependent of a `provide` after
  what was queued between the change and the fan-out, which for the provider's own child is its
  siblings. An application that leaned on an old order sees another.
- Bad, because a provider's dependents are queued at the next pop of the drain and not inside
  the provider's update: a reader of the code finds the wake in the absorb, the id queries of §1
  do not show it before that, and a dependent that had built earlier in the same drain is
  counted by the re-entry budget from its second re-entry, as an inbox id is.
- Bad, because `Source::read` of a model or a publishing element is exact only after a fan-out
  or when its last reader leaves: the first write to a field whose last reader left, while
  another field is still read, asks for one frame in which nobody builds. The second asks for
  none.
- Bad, because a write outside a pass still goes through the inbox's wake locks: five
  acquisitions of two locks for the mark that asks for a frame, one for each later mark of the
  turn.
- Bad, because the element table of the ledger is 8 bytes for every element slot, also for the
  elements that read nothing and own nothing.
- Bad, because a change of the set of types an element publishes walks the edges of the readers
  below it up to each one's first lookup, where today it reads one table entry a reader.
- Bad, because `depend_on_field` and the `FIELD_*` constants change type before 0.2.0, and every
  caller moves in one change.
- Bad, because an application imports `<Type>Fields` to write `form.name()`, and a field named
  as a method of `Model` is reached through its constant.
- Neutral, because a drain scoped by a mounted layout builder still hashes each element it pops
  into `ScopeMemo` (`owner/dirty_queue.rs:112-120`), a table of the drain that this record
  leaves: "no hash of a reader" is the ledger's and the absorb's, not that pop's.
- Neutral, because a keyed collection inside one model is not tracked per key. A row is its own
  source.
- Neutral, because ADR-0075's derived value is a source that is also a reader. This record gives
  it the edge, the count it would compare and the fan-out pass, and decides nothing else about
  it.

### Confirmation

- **The compiler.** `ReadSignal` has no write method and `Tracked` no `DerefMut`; `Model`,
  `Field` and `ReadSignal` are `!Send`, so a field written from a worker does not compile without
  a `ModelSender`. A half ends through `BuildHalf` alone, and a hook window through `HookWindow`.
  Compile-fail fixtures in `crates/flui-view/tests/ui/`, in place of the three that go:
  `field_of_another_model_is_refused.rs`,
  `depend_on_field_takes_its_own_providers_field.rs`, `observable_field_is_not_partial_eq.rs`,
  `tracked_model_lends_no_whole_mutable_borrow.rs`, `read_signal_has_no_write.rs`,
  `observable_of_more_than_64_fields_is_refused.rs`, `a_field_does_not_cross_a_thread.rs`. The
  existing `scope_ref_exposes_no_graph` and `depend_on_inherited_fields_needs_token` stay. The
  `const` size assertions of the Targets table.
- **Clippy.** `FieldMask::erase` and `FieldSet::from_bits` under `disallowed-methods` in
  `clippy.toml`.
- **The graph has no path to a reader's queue.** `Inner::scheduler` is a `BuildAdmission`, which
  has no `schedule`, so a write cannot reach `ExternalBuildInbox::admit_batch`, and the scaling
  scenario of the first row fails on any work of a write that grows with the readers.
- **No table of the ledger is keyed by a hash.** Costs hold this, not a reading of the code: the
  bytes row leaves no room for a table that grows with the rows, the 600-reader row holds the
  instructions a woken reader costs from the mark to its build, the release row holds a release
  that searches nothing, and the zero-allocation rows hold a read and a write.
- **Tests of `flui-view`** (`tests/signal_reads.rs`, `tests/provided_values.rs`,
  `tests/inherited_dependency.rs`, `tests/derive_hygiene.rs`, and unit tests of the ledger where
  a count has to be set or a walk counted), beside the rows of the table:
  `a_field_write_wakes_the_readers_of_that_field_alone`,
  `a_model_read_depends_on_the_fields_it_asked_for`,
  `a_read_inside_a_read_of_one_model_succeeds_and_a_write_inside_it_is_refused`,
  `a_tracked_update_that_panics_marks_the_fields_it_borrowed`,
  `a_reader_that_built_after_the_mark_is_not_woken_again`,
  `a_reader_that_read_out_of_order_keeps_one_edge_a_source` (a reversed order, and A, B, A),
  `a_source_read_again_after_another_takes_no_walk` (A, B, A from the second build on, and a
  `depend_on_fields` whose closure reads a signal: no walk and no relink),
  `a_build_in_the_order_of_its_last_takes_no_walk`,
  `a_reader_that_changed_its_read_order_finds_its_edges_in_order_again` (a first build reads A
  and C, every later one A, B, C: the second of those takes no walk and no relink),
  `two_readers_built_in_one_drain_keep_their_own_edges` (one holds an edge to a source the
  other reads for the first time, both out of order, no write between),
  `a_write_between_a_read_and_the_next_pop_wakes_the_reader` (from the tree observer after a
  build, and from the error view of a build that read and then panicked),
  `a_read_with_no_half_open_records_nothing` (and one through the sink of another element than
  the half's reader),
  `a_build_half_left_open_is_ended_as_a_half_that_unwound` (a `BuildHalf` dropped without `end`
  keeps what the edges held and what the build read; one that was forgotten is ended by the
  next `begin`, by a fan-out, with a write in between that the reader is then woken by, by
  `release_room` after sources were released so that it moves edges, by a deactivation and by
  an unmount, of its reader and of another element: each time every edge read keeps its fields
  and no edge is left with `in_half`),
  `a_signal_read_in_a_lifecycle_hook_subscribes_nothing` (in `create_state`, `init_state`,
  `apply_view` and `did_change_dependencies`, and for a hook that reads a signal and then writes
  it: nobody is woken, and the build that follows reads the new value),
  `a_lookup_in_apply_view_stands_until_its_reader_is_deactivated` (the hook that receives the
  build's own context),
  `a_first_state_that_unwound_keeps_its_lookups_as_a_hooks` (an `init_state` that looks a
  provider up and panics: a change of the provider builds the element again and the state is
  created),
  `a_lookup_that_reads_no_field_is_woken_when_what_it_finds_moves` (a closure that asks for no
  field of an inherited view's data, and a caller that uses only the `Option`: an element
  between the two starts publishing the type, and the reader is deactivated and activated
  where no provider stands; a change of a field wakes neither),
  `a_scope_refresh_wakes_the_readers_that_looked_a_provider_up` (and not a reader of signals
  alone in the same subtree),
  `a_reader_activated_again_runs_did_change_dependencies`,
  `a_reader_woken_while_inactive_builds_when_it_is_activated`,
  `a_provide_change_builds_its_dependents_after_the_siblings_its_reconcile_queued` (the
  provider publishes through `provide`; an `InheritedView` over the same children keeps the
  order of `main`),
  `a_signals_readers_build_ahead_of_the_inbox_ids_of_their_absorb`,
  `the_readers_of_two_sources_build_in_the_order_the_sources_were_marked`,
  `the_first_provide_of_an_element_mints_its_source_in_the_armed_build`,
  `a_source_released_while_marked_wakes_nobody`,
  `a_slot_released_minted_and_marked_in_one_turn_is_listed_once`,
  `an_edge_place_is_taken_again_only_after_its_reader_dropped_it` (sources released while their
  reader stays, new readers added, then the reader builds, is deactivated or unmounts: every
  list holds its own edges after each step, and no tombstone is left),
  `releasing_an_owned_source_takes_it_off_its_owners_list` (the first, a middle and the last of
  sixteen, then the rest, and an unmount of the owner after each),
  `a_write_before_a_frame_request_that_panics_is_built_by_the_next_frame`,
  `a_write_after_the_last_reader_left_asks_for_no_frame`,
  `a_field_whose_last_reader_left_costs_one_frame_and_then_none`,
  `a_source_marked_to_saturation_wakes_every_reader_of_the_marked_fields`,
  `a_reader_of_a_marked_source_reports_its_pending_reason`,
  `a_pending_mark_is_pending_build_work` (at the frame gate, at the drain's early return and at
  the build after a frame's disposals),
  `a_field_and_a_read_signal_compare_by_slot_and_field`,
  `an_uncompared_field_counts_as_changed_in_every_comparison`,
  `a_field_less_visible_than_its_struct_has_its_constant_alone`,
  `a_field_named_as_a_method_of_its_model_has_its_constant_alone`.
- **A test of `flui-runtime`** (`ui_runtime/tests/signal_write_routing.rs`):
  `a_field_written_from_a_worker_marks_that_field_alone`, through `send_model_write`.
- **Tests that keep their names and their assertions:**
  `an_element_is_woken_by_what_its_last_build_read`,
  `what_a_state_read_when_created_wakes_its_element_after_later_builds`,
  `a_build_that_panics_before_reading_keeps_its_dependency` and
  `a_read_in_build_subscribes_through_the_production_context`. Those that keep a name and take
  another body are under "The forms and the records this decision replaces".
- **CI.** The fixed gate runs the tests and the counts; `gh workflow run Perf --ref <branch>`
  counts the instructions of the scaling and fan-out rows, and `gh workflow run CI --ref <branch>`
  runs the `size` job.

## Pros and cons of the options

### 1. Keep two registries and tune each in place

- Good, because nothing public moves, and the last two tunings worked: a rebuild with unchanged
  reads asks the heap for nothing, and batching took the 600-reader write from 1.77 ms against
  1.01 for `setState` (dev profile) to 0.68 against 0.64 (release).
- Bad, because a write stays linear in its readers, with two copies of the list, a lock and
  six hash operations a reader, on state only the owner thread touches.
- Bad, because every rule is held twice, three of them already differently, and layout readers
  and derived values would each be written twice more.
- Bad, because the form stays twenty slots, and `depend_on_field` keeps a mask the compiler
  cannot tie to its read.

### 2. A derive that expands to one signal per field

- Good, because it is additive and small: the derive writes a struct of `Signal<T>` and the
  graph does not change.
- Bad, because a model of F fields is F allocations, F slots and F reader sets, and a reader of
  all of them holds F edges.
- Bad, because a whole-value read is F reads and a whole-value replacement F writes, each with
  its own comparison, its own trail entry and its own pass over its readers.
- Bad, because it leaves the two registries and the provider masks as they are.

### 3. A registrar per object, keyed by field path

- Good, because it is the shape with the most users. Swift's `@Observable` macro writes
  `access(keyPath:)` and `withMutation(keyPath:)` around each stored property (SE-0395), and
  Leptos and Dioxus derive typed field accessors for a store.
- Good, because a path reaches into nested and keyed data, which a 64-bit mask does not.
- Bad, because each implementation pays a table per object. Swift's registrar keeps
  `[AnyKeyPath : Set<Int>]` (`swiftlang/swift@1ff1cc11
  stdlib/public/Observation/Sources/Observation/ObservationRegistrar.swift:75`).
  `reactive_stores` 0.4.4 keeps `FxHashMap<StorePath, StoreFieldTrigger>` behind
  `Arc<RwLock<_>>`, its path a `Vec`, takes the write lock to find a trigger, and never calls
  its `remove` (`src/lib.rs:294`, `:321`, `:546`, `src/path.rs:3`, `src/store_field.rs:135`).
  `dioxus-stores` 0.7.10 keeps a tree of `HashMap<PathKey, SelectorNode>`, each node with a
  `HashMap` of subscribers (`src/subscriptions.rs:12-14`).
- Bad, because the provider half would still be a second registry: a registrar belongs to a
  value, and an inherited value is found by where the reader stands.

### 4. Versions pulled at build time, with no reader lists

- Good, because a write is one increment and no edge is stored on the source's side.
- Bad, because something has to ask every mounted reader each frame. An idle frame over a list
  of 10 000 cost 4.14 µs in ADR-0074 §8.1 and would cost a pass over 10 000 readers.
- Bad, because FLUI rebuilds elements from a dirty heap: a pull model fits a tree that is
  rebuilt from its root and diffed.

### 5. One ledger of edges with field masks, and a write that walks its source's list

- Good, because it shares everything with option 6 but the write: one owner, no lock on the
  ledger, the typed field dependency, an edge from the read on, and one rule set.
- Good, because the walk sees the readers, so a write nobody reads is known without
  `Source::read`, and a reader that reads after the write is not woken without a count of
  marks.
- Bad, because every write walks every edge of its source. A form that sets its twenty fields in
  one handler walks the model's readers twenty times; a pointer stream walks them once an event.
  A walk skipped when its fields are already pending needs the dirty list, and a rule for an
  edge added since: the state of option 6 beside the walk.
- Bad, because a write has the graph and not the tree, so the walk fills a second list, of woken
  readers, that lives from the write to the drain, with a bound and a bit of its own to hold a
  reader once. In option 6 the walk runs in the absorb and fills the buffer the absorb empties
  in the same call.
- Bad, because the walk runs in the writer's frame of the stack, an event handler, for a source
  of any size, and a derived value (ADR-0075) would be walked through at every write of any of
  its sources.

### 6. The same ledger, a marking write, a fan-out in the drain, and an edge from the read on

- Good, for the reasons under Consequences.
- Good, because each part is in use elsewhere. An edge that lives on its source's list and its
  reader's list, found again in place when the reader runs again through a cursor on the
  reader's list, is alien-signals' `Link`: its `link` runs at the read and tries the dependency
  just read, then the one after it, then the source's newest subscriber, which are steps 2, 1
  and 3 of §1 (`stackblitz/alien-signals@8734d386 src/index.ts:363`, `:391`,
  `src/system.ts:9-16`, `:51-65`). Its README says Vue 3.6 ports the algorithm. A write that
  only records what changed, with the readers found when the change is applied, is Compose's
  `SnapshotStateObserver` (`androidx/androidx@bd683627
  compose/runtime/runtime/src/commonMain/kotlin/androidx/compose/runtime/snapshots/SnapshotStateObserver.kt:41-43`,
  `:74-91`), whose token of one observation run drops the reads that run did not repeat
  (`ObservedScopeMap.kt:236`, `:262-265`): the role of this record's end of a half. A count on
  the source, copied to the edge at the read and compared when the reader is served, is Vue
  3.5's `Dep.version` and `Link.version` (`vuejs/core@6eb29d34 packages/reactivity/src/dep.ts:39`,
  `:121-123`, `:162`, `effect.ts:341-347`) and Preact signals' `_version`
  (`preactjs/signals@75a56dac packages/core/src/index.ts:463`, `:475`, `:526-531`). An aspect set
  per dependent of an inherited value is Flutter's `InheritedModel` (`flutter/flutter@ae9b586f
  packages/flutter/lib/src/widgets/inherited_model.dart:219-257`), which keeps a `HashSet` per
  dependent in a `HashMap` per provider (`framework.dart:6274`) where this record keeps a `u64`
  on an edge.
- Good, because two defects those sources carry are designed out. alien-signals links a source
  again when it is read out of order and the reader is not the source's newest subscriber
  (`system.ts:62-65`); the search of §1 walks the reader's list once when its hint misses, so
  it keeps one edge a source in any order. Compose and
  alien-signals key or stamp by object identity in a garbage-collected heap; here a source is a
  generational slot, so a stale handle is a typed error and not a read of another value.
- Bad, because the use of the count is this record's own. Vue and Preact compare it when a
  subscriber asks whether to run again; here the fan-out compares it to skip a reader that read
  after the mark, and zeroes it, which neither does. No cited source runs that rule.
- Bad, because a write does not know its readers: the frame it asks for rests on `Source::read`,
  a set kept beside the edges it summarises.
- Bad, because a completed build has to tell this build's fields from the last one's on an edge
  that holds one set: the scratch `touched`, one entry for each distinct edge the build read.
- Bad, because 64 fields is the ceiling of a model, and nested or keyed data is another source.
- Bad, because it changes three crates' public reads before 0.2.0 and touches the build drain.

### 7. Option 6 with each read buffered to the end of its build half

- Good, because it is what the build owner's ledger does today, and the edges of a reader are
  written in one pass over one buffer.
- Good, because the reset needs no scratch: the buffer is this build's fields, and the edge
  holds the last build's until the apply.
- Bad, because the reason for the buffer does not carry over. The build owner defers because
  the tree is read-only during a build (`context/live_build_context.rs:62`); the new ledger is
  the graph's, which a read already borrows.
- Bad, because each read is handled twice, once into the buffer and once onto its edge, and the
  buffer holds a record for each read where `touched` holds one for each distinct edge: a build
  that reads one theme signal for each of the 1 000 rows it lays out keeps 1 000 records where
  `touched` keeps one. For a build whose reads are all of distinct sources both hold the same
  count.
- Bad, because the buffer is state with rules of its own: a reader it names, a `begin`, a mark
  made between a read and its apply, which no edge shows, and a buffer left by an unwind, which
  holds reads that exist nowhere else and has to be finished by whoever meets it. With the edge
  written at the read, what an unwind can leave is a flag, and no read is lost with it.
- Neutral, because `Source::read`, `marks` and `seen` are needed either way: they belong to the
  write that marks and the walk that is deferred, not to where a read is applied. So are the
  tombstones, which belong to the reader's list and the release.

## More information

- The question this record answers: [flui#1254](https://github.com/vanyastaff/flui/issues/1254),
  and ADR-0074 §5.5, which keeps two registries and names their unification as open.
- Swift: [SE-0395 Observability](https://github.com/swiftlang/swift-evolution/blob/d0aae69cad105358714847c79c2d4be5f16019fb/proposals/0395-observability.md),
  sections "Proposed solution" and "`withObservationTracking(_:onChange:)`", and
  `swiftlang/swift@1ff1cc1170617ab23ab74aa8b741c8daca1903f6`, the file cited above.
- Compose: `androidx/androidx@bd68362782016681b60bc8f0a8824e02e823aae1`, the two files cited
  above.
- alien-signals 3.2.1: `stackblitz/alien-signals@8734d386d925025d0e99419bd9161c17b112c5ee
  src/system.ts`, and `README.md:21` and `:56` of the same commit for the port to Vue 3.6.
- Vue 3.5.13 and Preact signals: the commits in the header, at the lines cited.
- Leptos and Dioxus: the crates.io tarballs of `reactive_stores` 0.4.4 (2026-09-26) and
  `dioxus-stores` 0.7.10 (2026-07-30), at the lines cited.
- Flutter 3.50.1: `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7`,
  `packages/flutter/lib/src/widgets/inherited_model.dart`, `framework.dart` and
  `media_query.dart:49`, `:1309`, `:1656` (`MediaQuery` as an `InheritedModel` of aspects).
- FLUI's own measurements: ADR-0074 §8.1 (2026-09-22, and the fan-out rows of 2026-12-25), from
  `cargo bench -p flui-widgets --bench signals_rebuilds`.
- Revisit when the fan-out row of the Targets table cannot be met by the ledger and the marking
  write, on which §2 rests; when a model needs more than 64 fields or per-key tracking inside
  one value, which is the case for a path-keyed table beside the mask (option 3); when ADR-0075
  is accepted, which adds a source that reads; and when the render drivers of ADR-0085 §3 are
  accepted, which add the layout and paint readers of its §4 to the edge.
