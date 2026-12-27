# ADR-0549: A reactive read is an edge of one ledger, and a field of a model is a bit of its source

- **Status:** Proposed (2026-12-27)
- **Date:** 2026-12-27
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
keeps both and leaves their unification open. The facts below are read at `ef77dfebb`.

| Fact | Evidence |
|---|---|
| A signal's readers and an element's reads are two `Membership` sets: four entries inline, then a `Vec` with an `FxHashMap` of positions | `reactive/membership.rs:15-23`, `reactive/mod.rs:132`, `:210` |
| A read in `build` borrows the graph three times, moves the value's box out and back, and looks the element up in a hash table | `reactive/mod.rs:1021`, `:1040`, `:814-828` |
| A write copies the reader list twice, takes the cross-thread inbox's lock and hashes each reader into it | `reactive/mod.rs:1172-1186`, `reactive/membership.rs:118`, `owner/build_owner/external_scheduler.rs:59-71`, `owner/external_build_inbox.rs:107`, `:296-308` |
| The drain's absorb then hashes each reader three more times and reads its depth from the tree, and the pop that builds it hashes it twice more | `owner/external_build_inbox.rs:146`, `owner/build_owner/build_pass.rs:981-996`, `:484-488`, `:610-613` |
| The inbox is three `CrossThreadMutex` fields, and a signal write on the owner thread passes through them: the "Not" column of "State only the owner thread touches" | `owner/external_build_inbox.rs:164-166` |
| An inherited read is one 48-byte `Edge` on two intrusive lists. The reader's list is entered by its element's slot, the provider's through a hash table of the providers something reads. A provider that changed walks its list and pushes each dependent on the dirty heap at the depth the edge carries | `owner/inherited_dependencies.rs:47-65`, `:97-99`, `:122-171`, `owner/element_owner.rs:492-516` |
| Reset on build, and "a build that unwound keeps its reads", are written once in each registry | `reactive/mod.rs:698-730`, `:759-795`; `owner/build_owner/build_pass.rs:620-639` |
| The two registries order a source's readers by different rules: a provider's stand in the order each first read it; a signal's reader that builds leaves the list and joins it again at the end | `owner/inherited_dependencies.rs:3-4`; `reactive/mod.rs:698-718`, `tests/signal_reads.rs:221-243` |
| A lifecycle hook's read is kept by one registry and dropped by the other: an inherited value read in a hook stays a dependency until its reader is deactivated; a signal read there is subscribed at the read and forgotten by the build that follows | `element/behavior.rs:64-83`, `owner/inherited_dependencies.rs:181-191`; `context/live_build_context.rs:200-203`, `reactive/mod.rs:698-718` |
| Between a build and the place its inherited reads are applied, code the framework does not own runs with the write guard down: the tree observer, the build profile, the application's error view | `owner/build_owner/build_pass.rs:618`, `:634-638`, `owner/build_owner/first_build.rs:176-177`, `element/behavior_commons.rs:229-233` |
| A signal write with no reader asks for no frame and moves no build premise | `owner/external_build_inbox.rs:296-301`, `:375-378` |
| `depend_on_field(mask, f)` hands `f` the whole provider, so the mask and the read agree only by the author's care, in 13 accessors of `MediaQuery` alone; its doc says no field can be read without depending on it | `context/build_context.rs:808-809`, `:845-851`, `environment/media_query.rs:250-404` |
| A write to a signal of 600 readers and its frame take 0.68 ms against 0.64 for one `setState` on the readers' parent (release, 2026-12-25): about 70 ns of scheduling a reader | ADR-0074 §5.10, §8.1 |
| No catalog widget takes a signal as an input yet: the matches are doc examples, one private state and one test | `git grep 'Signal<' -- crates/flui-widgets/src 'packages/*/src'` |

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
- No hash of a reader or of a source, and no allocation, in a read, a write or a fan-out whose
  shape did not change, and a model of F fields is one allocation.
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
6. **The same ledger, a write that marks its source, and a fan-out in the drain.** A write
   records which fields changed. The drain walks a marked source's edges once, before its next
   pop, and a count of marks on the source tells a reader that read before a mark from one that
   read after it.

## Decision

Chosen option: 6, because it has a single owner for a read and a field dependency the compiler
checks, as option 5 has, and a write whose cost does not depend on its readers, which option 5
gives up. The ledger is the build owner's taken to its end: that ledger already holds an
inherited read as an edge on two lists with a field mask, and a signal read is the same edge
with another kind of source.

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

`FieldMask::erase`, which lowers a typed mask to a `FieldSet`, becomes `pub` for the graph's
crate, as `Signal::from_slot` is. What the fixture `field_mask_erase_is_private` held, that an
application cannot record an untyped set as a dependency, is held where a set is consumed: a
`ScopeRef` yields no sink (`scope_ref_exposes_no_graph`), `depend_on_inherited_fields` takes the
crate token (`depend_on_inherited_fields_needs_token`), and `clippy.toml` lists
`FieldMask::erase` under `disallowed-methods`, expected at the call sites of `flui-foundation`
and `flui-view` (ADR-0303).

**The ledger** is the graph's, one per presentation, in `flui_view::reactive`, private to the
crate:

```rust
/// A signal, a model, or an element that publishes to its subtree.
struct Source {
    /// `None` for a publishing element, whose values are its element's.
    value: Option<Rc<RefCell<dyn Any>>>,
    owner: Option<ElementId>,
    /// The fields some read names. It gains a field at the read and is made exact by a fan-out
    /// of this source: between two it may name a field nobody reads any more, never miss one.
    read: FieldSet,
    /// The fields marked since its last fan-out.
    dirty: FieldSet,
    /// Its readers, in the order each first read it.
    first: EdgeAt,
    last: EdgeAt,
    readers: u32,
    /// The marks it took since its last fan-out. Saturates.
    marks: u32,
    /// An edge of the reader being applied: see "After the build half".
    hint: EdgeAt,
    /// Whether what a reader finds depends on where the reader stands.
    positional: bool,
    /// Whether the dirty list holds this slot. A release leaves it set.
    listed: bool,
}
const _: () = assert!(size_of::<Source>() <= 64);

/// What one reader reads from one source.
struct Edge {
    /// `SourceAt::ABSENT` for a lookup that found no provider, `SourceAt::FREE` for a free place.
    source: SourceAt,          // u32
    /// The source's `marks` when the reader's latest build half first read it.
    seen: u32,
    reader: ElementId,
    build: FieldSet,           // the fields its latest build read
    lifecycle: FieldSet,       // the fields a lifecycle hook read
    next_of_reader: EdgeAt,
    previous_of_source: EdgeAt,
    next_of_source: EdgeAt,
}
const _: () = assert!(size_of::<Edge>() <= 48);

/// One read, from the read to the end of its build half.
struct Read {
    /// `None` for a lookup that found no provider.
    source: Option<SignalSlot>,
    fields: FieldSet,
    /// The source's `marks` when the read was recorded.
    seen: u32,
    /// Recorded by a lifecycle hook.
    lifecycle: bool,
}
```

`Source` slots are minted through `GenSlots` (ADR-0313), as signal slots are today. A reader's
list starts at its element's slot in a dense table of `EdgeAt`, where the edge names the element
(a slot another element took since is no answer), and a source's list starts at the source: a
read, a write and a fan-out hash no reader and no source. A positional lookup still finds its
provider by type in the node's inherited scope, which this record leaves as it is.
`InheritedDependencies` with its `DependentRecord`,
`Membership`, `Inner::element_reads`, `Node::element_readers` and `Inner::previous_reads` are
deleted. `BuildOwner::dirty_reasons`, the hash map the absorb and the pop consult for every woken
reader, becomes entries reached through `flui_foundation::SlotIndex<ElementId>`, which compares
the whole key at the slot.

The edge is 44 bytes of fields in 48. The kind of a layout or paint reader goes into the four
spare bytes when the render drivers of ADR-0085 §3 exist: a `u8` beside the reader's id, with one
more arm of the fan-out. An enum of two ids has no niche for its tag and would make the edge 56
bytes.

**A read** in `build`, or in the `provide` that opens a build (ADR-0322 §5), is recorded, not
applied. The sink of the building element appends a `Read` to the ledger's read buffer under one
borrow of the graph, takes `seen` from the source's `marks`, and adds the fields to the source's
`read`. A read of the source just read, by the same kind of caller, adds its fields to that
record. A lookup of a positional source is recorded through the same buffer, with the source its
provider answered. The buffer keeps its room between builds and holds the reads of one build half.
A signal read names `FieldSet::ALL`.

A lookup of a positional source is recorded before its value is returned. For a signal or a
model, no mark can fall between the loan of the value and the record of the read: a write to a
source inside its own read is `SignalError::Reentrant`, and a read that records runs only while
an element builds, when every write is refused (ADR-0074 §5.2).

**A read in a lifecycle hook** (`init_state`, `did_update_view`, `apply_view`,
`did_change_dependencies`, `activate`) is recorded by what a wake can do for it. A hook's lookup
of a positional source is a `lifecycle` field: a change runs `did_change_dependencies`, the hook
that reads again. A hook's read of a signal or a model returns the value and records nothing, as
`peek` does: the context a hook receives hands `ReadScope::scope` no sink. No hook runs again for
a signal, so the wake would be a build that reads nothing new. This is the last rule of ADR-0074
§5.2 (`a_signal_read_in_a_lifecycle_hook_subscribes_nothing`); `main` reaches it by subscribing
at the read and forgetting at the build that follows.

**After the build half** `Ledger::apply(reader, completed)` moves the buffer onto the reader's
edges, in one place for every kind of source, before any other element builds:

- A build that completed leaves `build` on each of the reader's edges holding what this build
  read, and drops each edge left with no field. A read is matched to the edge after the last one
  matched, so a build that reads what its last build read, in that order, walks its list once.
- The first read that is not the next edge sets `hint`, on the source of every edge of the
  reader, matched or not, to that edge. From there a read finds its edge at its source's `hint`,
  accepted only when the edge there names this reader and this source; a miss adds an edge at the
  end of both lists and hints it. A free place names `SourceAt::FREE`, so a hint left by another
  reader, by a dropped edge or by a compaction of the arena matches nothing, and no stamp has
  to say whose apply wrote it. An apply costs the reader's edges plus its reads in any order,
  and a reader holds one edge a source, also when it reads A, then B, then A again. The edge of
  the lookups that found no provider is noted by that same walk.
- A build half that unwound, or whose build was recovered with an `ErrorView`, says nothing about
  what the element reads: its reads are added, and nothing is reset or dropped.
- An edge whose fields all come from this apply takes the `seen` of its first read. An edge that
  keeps earlier fields (a `lifecycle` field, the reads an unwound build did not replace) keeps
  the smaller of the two.
- A read whose source was released before the apply is dropped.

An edge of a signal or a model ends when its reader completes a build that does not read it, when
the reader unmounts, or when the source is released. A positional edge, with its `lifecycle`
fields, also ends when its reader is deactivated: what the reader finds depends on where it stands
next. The element remembers that its deactivation ended one (a flag of its `ElementCore`, dropped
with the element), and its activation takes the flag: `did_change_dependencies` runs before the
build that follows (`a_reader_activated_again_runs_did_change_dependencies`).
`InheritedDependencies::inactive`, the hash set that holds this on `main`, goes with its ledger.
A signal or model edge stands through a deactivation. Its reader, woken while inactive, cannot
build and keeps its dirty flag for its activation, as an inbox id does today.

**A source's readers stand in the order each first read it**, and an edge its reader reads again
keeps its place. The fan-out wakes them in that order, which is the order peers of one depth
build in, and `Reactive::readers_of` lists them in it. This is the inherited registry's rule. It reverses the signal registry's, where the
order of peers depends on which of them last built alone: an order that follows from the history
of rebuilds, not from the tree or from the code. Keeping the place costs no write to the source's
list when a reader builds. `changing_read_sets_preserves_peer_rebuild_order` asserts the old rule
(the reader that built goes last); it keeps its name and is rewritten to assert that the peers
build in their first order after every round.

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
The dirty list holds a slot once and keeps its room.

A mark that returned `Pending` is accepted build input, and it is admitted the way
`schedule_build_for` admits an element on the owner thread
(`owner/build_owner.rs:520-535`, `owner/element_owner.rs:422-440`): the build premise moves, and
the frame request is told whether the work is fresh. The graph keeps one handle for this, the
inbox and the frame hook that `ExternalBuildScheduler` holds, with one method and no `schedule`:

```rust
/// The inbox and the frame hook of one build owner.
pub(crate) struct FrameRequest { /* Arc<ExternalBuildInbox>, Option<Arc<dyn Fn() + Send + Sync>> */ }

impl FrameRequest {
    /// Build input was accepted on the owner thread: the premise moves, and a frame is asked
    /// for when `fresh` or when a wake is still owed.
    pub(crate) fn admitted(&self, fresh: bool);
}
```

`ExternalBuildScheduler` becomes a `FrameRequest` and its `schedule`, for `RebuildHandle` and for
requests from other threads, whose `UiCommand::SignalWrite` runs on the owner thread and ends in
the same `mark`. A signal or model write passes `fresh` to `admitted`, as a schedule passes
whether its element was newly queued: a burst of writes to one source asks once. A provider
marks through `ElementOwner::mark_published`, which follows the pass's `FrameWake` as
`ElementOwner::schedule_build_for` does: asked now outside a pass, owed to the end of the pass
inside one. Whether a wake is owed stays in one place, `WakeLedger::owed` behind the inbox's
`current_wake` lock (`owner/external_build_inbox.rs:36-39`): `admitted` takes that lock once a
mark, as every `schedule_build_for` does, and the ledger keeps no copy of it. So a write copies
no reader and hashes nothing, and the one lock it takes is the wake's, whatever the number of
its readers.

**The fan-out** is the first step of the drain's absorb (`BuildOwner::absorb_mid_drain_inbox`),
which already runs before every pop. It takes each slot off the dirty list in the order listed
and clears `listed`. A slot that is clean is skipped. Otherwise it walks the source's edges once:

- an edge whose fields meet `dirty` and whose `seen` is below `marks` wakes its reader, and so
  does every edge whose fields meet `dirty` when `marks` is saturated;
- a `seen` that is not zero goes back to zero, and the fields of every edge are gathered into
  `read`;
- then `dirty` and `marks` are cleared.

`marks` and `seen` are the one thing the deferred walk needs: they tell a reader that read before
a mark from one that read after it, inside one window, from a source's first mark to its fan-out.
Outside a window both are zero. A window is short: it opens at a mark and closes before the next
pop of a drain.

A woken element goes through the routine an inbox id goes through: `mark_needs_build`, its
reasons merged (`SignalChange` for a signal or a model, `DependencyChange` and a pending
`did_change_dependencies` for a positional source), its depth read from the node the routine
already touches, and the re-entry budget for an element that built in this drain. The edge
carries no depth, so a reader moved by a `GlobalKey` is queued where it stands.

The read buffer is empty at every fan-out: a build half and its apply are one step of the drain,
which holds `&mut BuildOwner` as the fan-out does, and the fan-out refuses a buffer that is not
empty with a `BUG:` panic (`the_fan_out_refuses_a_read_buffer_that_was_not_applied`).

**What the next absorb takes has one predicate.** `BuildOwner::has_unabsorbed_work` answers for
the inbox and the dirty list, and the three places that ask `ExternalBuildInbox::has_pending`
today ask it instead: `has_dirty_elements` (`owner/build_owner.rs:649-661`, the gate of the
binding's frame and of the layout builder), the drain's early return
(`owner/build_owner/build_pass.rs:171-175`) and the build after a frame's disposals
(`owner/build_owner/inactive_elements.rs:132`). `has_pending` keeps no other caller outside the
inbox, so a question about pending work cannot count the inbox and miss a mark.
`pending_rebuild_reasons` reads the element's edges against the dirty sources. `dirty_count` and
`pending_external_builds` count ids, and a mark is not an id: their docs say so, and a test that
means "no build work is pending" asks `has_dirty_elements`.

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
    /// How many fields the derive numbered: at most 64.
    const FIELDS: u32;
    /// The fields whose values differ between `self` and `old`.
    fn changed_fields(&self, old: &Self) -> FieldMask<Self>;
}

/// One field of `M`: its bit and how to reach it. Made by the derive.
pub struct FieldOf<M: 'static, T: 'static> { /* bit, fn(&M) -> &T, fn(&mut M) -> &mut T */ }
impl<M, T> FieldOf<M, T> { pub const fn mask(&self) -> FieldMask<M>; }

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
pub struct ReadSignal<T: 'static> { /* SignalSlot, &'static projection */ }
impl<T> From<Signal<T>> for ReadSignal<T> { .. }
impl<M: Observable, T> From<Field<M, T>> for ReadSignal<T> { .. }
// get, with, try_get, try_with

/// A value whose fields are reached through `FieldOf` alone; it notes each one asked for.
pub struct Fields<'a, M> { .. }
impl<'a, M> Fields<'a, M> { pub fn get<T>(&self, field: &FieldOf<M, T>) -> &'a T; }
```

`#[derive(Observable)]` (`flui-macros`) takes a non-generic struct with named fields, at most 64,
and writes:

- `pub const FIELD_<NAME>: &'static FieldOf<Self, T>` per field, at the field's visibility, bits
  in declaration order;
- `impl Observable`, whose `changed_fields` compares each field with `!=`. A field that is not
  `PartialEq` is a compile error at the field, unless it carries `#[observable(uncompared)]`,
  which counts it as changed in every comparison;
- a trait `<Type>Fields`, implemented for `Model<Type>`, with one method per field that is as
  visible as the struct: `fn name(self) -> Field<Type, String>`, which is
  `self.field(Type::FIELD_NAME)`. A field named as an inherent method of `Model` has its constant
  alone.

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
  field's bit, with `ALL` for a signal. Neither compares the address of a `FieldOf` or of a
  function, which a `const` of reference type does not keep the same across crates.
- **A model crosses a thread as its `ModelSender`.** The closure of a `UiCommand::SignalWrite`,
  which is addressed by slot, attaches it on the owner thread and names the field there:
  `sender.attach().field(Form::FIELD_NAME)`. `Model`, `Field` and `ReadSignal` are `!Send`.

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
    // Built again when `name` or `agree` is written, not `email`: one edge, two bits.
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let ready = self.form.read(ctx, |form| {
            !form.get(Form::FIELD_NAME).is_empty() && *form.get(Form::FIELD_AGREE)
        });
        Opacity::new(if ready { 1.0 } else { 0.4 }).child(Text::new("Save"))
    }
}
```

### §3 An element that publishes is a positional source

An `InheritedView`'s element, and an element that publishes through `provide` (ADR-0322 §5),
takes a `Source` slot with no value when it first publishes and releases it when it unmounts.
Its accessor answers a lookup with the value, the source and, where the element keeps one bit
per published type, that bit (`ProvidedRef`). The lookup itself is unchanged: the nearest
provider of a type is found in the node's inherited scope.

- **A provider that changed marks its source.** `InheritedBehavior::on_view_updated` computes
  `changed_fields` with no borrow of the graph held, then calls `ElementOwner::mark_published`
  with it, and `Publication::publish` with the bits of the values that changed.
  `ElementOwner::notify_dependents` is deleted. The dependents are woken by the fan-out before
  the next pop, which is before any of them that existed builds: they stand below the provider.
  One that mounts in the same pop reads the new value inside the window and is not woken.
- **A lookup that finds no provider** is an edge whose source is `SourceAt::ABSENT`, on the
  reader's list alone (ADR-0187). No mark reaches it; deactivation and the refresh of a
  subtree's scope treat it as they treat any edge of a positional source.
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
  (`MediaQuery::padding_of`). A `FieldOf` of another data type does not compile.
- **`InheritedData` is replaced by `Observable`.** `MediaQueryData` and `ThemeData` derive it;
  `InheritedView::changed_fields` keeps its signature and a provider writes it as
  `self.data().changed_fields(old.data())`. `field_mask_diff` and the `FieldMask`-typed
  `FIELD_*` constants are deleted with the trait.
- **The mapping decisions of ADR-0074 §5.5 are stated once, in §1:** the fields of a build stand
  until the element's next completed build (Flutter keeps them until the element is deactivated,
  `flutter/flutter@ae9b586f packages/flutter/lib/src/widgets/framework.dart:4826-4830`), the
  fields of a lifecycle hook until the element is deactivated or unmounts, and a build that
  unwound keeps what it had.

### §4 Failure paths

- **User code never runs under the graph's borrow.** A read or a write closure runs on a lent
  value; `changed_fields`, `PartialEq` and `update_should_notify` run before `mark`; a replaced
  value drops after `mark`, under its own containment (ADR-0281). A write's trail entry
  (ADR-0496) and its `tracing` event are emitted after `mark`, with the count `Source::readers`
  keeps: the readers that hold an edge to the written source, whatever field each reads.
  `Ran::Write::readers` says so in its doc, which today says "how many elements read the
  signal". The fan-out runs no code the graph does not own, and emits its events after the last
  listed slot is cleared.
- **A read whose closure panics** is recorded before the panic resumes, with the fields read so
  far, so a recovered build can be woken by a later write (ADR-0074 §5.3).
- **A write whose closure panics** commits what it changed: the value stays as the closure left
  it, the fields `Tracked` lent mutably (the whole value for `Signal::update`, the one field for
  `Field::update`) are marked, and the first panic resumes. `mark` is three stores and a push
  into kept room, so no panic can leave a part of the readers invalidated. `set_if_changed`
  whose comparison panics commits and marks nothing.
- **A mark between a read and the end of its build half.** The tree observer, the build profile,
  the application's error view and a `tracing` subscriber run after a build and before its
  apply, with the write guard down. A mark made there finds the read in `Source::read` and
  raises `marks` past the read's `seen`, so the edge the apply writes is woken by the next
  fan-out (`a_write_between_a_read_and_the_end_of_its_build_half_wakes_the_reader`). No rule
  about where the apply stands holds this.
- **A frame request that panics** is contained where it is today
  (`ExternalBuildInbox::request_frame_contained`): the source stays on the dirty list, the wake
  stays owed in the inbox, and the next mark or request retries it.
- **A reader or a source that leaves while a mark is pending.** An unmounted reader has no edge
  when the fan-out runs. A released source is cleared, all but `listed`: the fan-out skips a
  listed slot that is clean and serves a source minted into the slot and marked since, so a slot
  stands on the dirty list once however often it is released, minted and marked in one turn. A
  graph that closes drops its dirty list with its sources, and a later write is
  `SignalError::OwnerClosed`.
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
  64 fields does not derive. The dirty list is bounded by the source slots and the read buffer by
  the reads of one build half.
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
on request.

| Target | Bar | Held by |
|---|---|---|
| A write, for any number of readers | 0 allocations, and the same instructions at 6 readers and at 600 (`hold_scaling`'s 5%) | `perf_scaling_a_write_costs_the_same_for_any_number_of_readers` (`flui-view` `perf`) |
| A burst of writes | 1 000 writes to one source in one turn: 1 frame request, 1 build of its reader, 0 allocations | `a_thousand_writes_in_one_turn_ask_for_one_frame_and_build_once` (`flui-view` `tests/signal_reads.rs`) |
| A write nobody reads | a signal no element reads, and a field of a model whose other fields are read: 0 frame requests, the build premise unmoved, no pending build work | `a_write_nobody_reads_asks_for_no_frame`, `a_field_write_no_reader_names_asks_for_no_frame` |
| Fan-out to 600 readers, the "setting read by 3×200 cells" of ADR-0074 §8.1 | 1 200 elements built, as today; the change and its frame cost at most the instructions of one `setState` on the readers' parent; the bench's release median at most 1.00 of that variant's (1.06 on 2026-12-25) | `perf_a_signal_of_600_readers_costs_no_more_than_set_state_on_their_parent` (`flui-widgets` `perf`); `signals_rebuilds` |
| A build that reads what its last build read | 0 allocations, one walk of its edges | existing `rebuilding_element_with_unchanged_signal_dependencies_asks_the_heap_for_nothing`; instructions of `perf_rebuilding_a_reader_of_eight_sources` |
| A build that reads in another order, or one source twice with another between | one edge a source, and the apply's instructions linear in edges plus reads | `a_reader_that_read_out_of_order_keeps_one_edge_a_source` |
| Twenty fields of one model read by one element | 1 edge; the model is 1 allocation, a field none | `twenty_fields_of_one_model_are_one_edge_and_one_allocation` |
| The 20-field form, one keystroke | 4 elements built, as with twenty signals (ADR-0074 §8.1); the Save cell holds 1 edge where it held 20 | `perf_a_keystroke_in_a_form_of_twenty_fields_builds_its_field_and_its_reader` |
| 10 000 rows, each reading its own signal | at most 48 bytes of ledger an edge, 64 a source and 4 an element slot, and no hash table that grows with the rows; one changed row builds 2 elements | `a_read_keeps_one_edge_of_room`; existing `perf_scaling_a_rebuild_of_one_element_costs_the_same_on_any_tree_size` |
| A clean frame over 10 000 mounted readers | no element built, 0 allocations, and the same instructions over 100 readers and over 10 000 (`hold_scaling`'s 5%) | `perf_scaling_a_clean_frame_costs_the_same_over_any_number_of_readers`; the bench's idle row (4.14 µs in ADR-0074 §8.1) |
| Sizes | `Edge` at most 48 bytes, `Source` 64, `Model<M>` and `ModelSender<M>` 12, `Field<M, T>` 24, `ReadSignal<T>` 24 | a `const` assertion beside each type |
| A provider that changed | the work counts of the two existing scenarios equal their files | `perf_scaling_an_inherited_change_rebuilds_only_its_dependents`, `perf_scaling_a_published_value_change_rebuilds_only_its_readers` |
| Field reads of `MediaQuery` and `Theme` | every assertion of the two acceptance files holds; the one call that passes a mask (`media_query_fields.rs:93`) passes the field's `FieldOf` | `crates/flui-widgets/tests/media_query_fields.rs`, `packages/flui-material/tests/theme_fields.rs` |
| Code size | a field read is compiled per value type, not per field: the gallery's size stays inside the `size` job's 2% | the `size` job on the branch |

### The forms and the records this decision replaces

Each replaced form goes with all of its users in the change that replaces it ("A replacement
finishes in its own change").

- **The two registries.** `InheritedDependencies`, `DependentRecord` and the drain's record
  buffer; `Membership`, `Node::element_readers`, `Inner::element_reads` and
  `Inner::previous_reads`; `Inner::scheduler`, which becomes a `FrameRequest`;
  `ElementOwner::notify_dependents`; the hash map `BuildOwner::dirty_reasons`; the three reads
  of `ExternalBuildInbox::has_pending` named in §1. `ReaderSink::subscribe` takes a second
  argument, in `flui-view`'s sinks and `flui-foundation`'s tests. Two tests are rewritten with
  their names kept: `changing_read_sets_preserves_peer_rebuild_order` (§1) and the unit test
  `a_build_that_unwinds_keeps_its_previous_read_set`, which drives `begin_element_build` and
  `register_element_reader` and reads the inbox after a write, none of which this decision
  keeps, and asserts the same thing through `Ledger::apply` and a fan-out. The tests of
  `packages/flui-material/tests/text_field.rs` that read `pending_external_builds` to say that
  nothing was queued ask `has_dirty_elements`.
- **`InheritedData`, `field_mask_diff`, the `FieldMask`-typed `FIELD_*` constants and
  `depend_on_field(mask, f)`.** In `flui-view`: the trait and its re-exports (`view/mod.rs`,
  `lib.rs` and its prelude), the 13 accessors and `depend_on_fields` of
  `environment/media_query.rs`, `RenderObjectContext::depend_on_field` (`view/render.rs:141`),
  and the tests `tests/provided_values.rs:1248` and `tests/derive_hygiene.rs`. In `flui-widgets`:
  `text/text.rs:301`, `overlay/placement.rs:83`, `app/widgets_app.rs:302-310` and
  `tests/media_query_fields.rs:93`. In `flui-material`: `theme.rs:108-158`, `theme_data.rs:773`
  and `material.rs:214`. In `flui-sdk`: `tests/surface.rs:222-226`, which names the trait
  through the SDK's paths. In `flui-macros`: the derive, its docs in `src/lib.rs`, its rows in
  `README.md` and `ARCHITECTURE.md:138`.
- **Three compile-fail fixtures** go with what they held:
  `depend_on_field_takes_its_own_providers_mask`, `inherited_data_field_is_not_partial_eq` and
  `field_mask_erase_is_private`, whose rule moves to the three checks of §1.

These sections of accepted records state a rule this record changes:

- ADR-0074 §5.2, for how a read is recorded and where reader sets are kept (its first two
  bullets); §5.3, for how a write reaches its readers (the diagram, the first two bullets, the
  re-entrancy bullet for a read inside a read, and "durably enqueued as one batch" in the unwind
  bullet); §5.5 in full; the account of how readers are scheduled in §5.10 and §8.1; and the
  first Negative of §6. §5.1, §5.4, §5.6 to §5.9, the guidance of §5.10, the build-time refusals
  of §5.2 and its rule that a read outside build subscribes nothing stand.
- ADR-0085 §2, for `ReaderSink::subscribe` and for the list of handles in `read_scope`, which
  gains `FieldSet`, `FieldMask`, `Observable`, `FieldOf`, `Model`, `ModelSender`, `Field`,
  `ReadSignal` and `Fields`. Its §4 is not accepted: §1 gives its phase-typed reader a place,
  and its marking rule and guards wait for the drivers of its §3.

These records and documents keep their decisions and name a replaced form:

- ADR-0322 §5 (the values a `provide` replaced are dropped after "their dependents scheduled",
  which becomes after their source is marked; "`InheritedDependencies` in the build owner"),
  ADR-0187 (the ledger a missing lookup is an edge of), ADR-0448 §2 (the handles compared by
  identity gain three), and the passage of ADR-0085 §5 that measures `element_reads`.
- `crates/flui-view/ARCHITECTURE.md` (the sections on the two registries, on field masks and on
  the two tests named above), `crates/flui-foundation/ARCHITECTURE.md` (`ReaderSink::subscribe`),
  the `flui-macros` documents above, `docs/gaps.md` (the bytes a dashboard row keeps in "the
  build owner's ledger of inherited reads"), and the fragments of `changelog.d/` that name the
  derive or `depend_on_field`.

### Consequences

- Good, because one structure and one rule set answer who reads a signal, a field and an
  inherited value, and the next kind of reader or source adds a variant.
- Good, because a mark is three stores and a push: no allocation, no copy of the readers, no
  hash, and nothing for a panic to interrupt.
- Good, because the three rules the registries disagree on have one answer each: the order of
  peers, a hook's read, and a write between a read and its apply.
- Good, because a model of twenty fields is one allocation and one source, and a reader of all
  twenty holds one edge.
- Good, because a field read and a field write are tied to their bit by `FieldOf`, where today
  13 accessors pair a mask with a closure by hand.
- Good, because the catalogs can take `ReadSignal<T>` inputs that cannot write.
- Bad, because a read is applied after its build half, not at the read: the ledger does not show
  a build's reads as edges until then. A write in between is served by `Source::read` and the
  count of marks: two fields that a design applying each read at the read would not carry.
- Bad, because readers of one signal at one depth build in the order each first read it, where
  today the one that last built alone goes last. An application that leaned on the old order
  sees another.
- Bad, because a provider's dependents are queued at the next pop of the drain and not inside
  the provider's update, and one that had built earlier in the same drain is counted by the
  re-entry budget from its second re-entry, as an inbox id is. The order of builds is the same;
  a reader of the code finds the wake in the absorb.
- Bad, because `Source::read` is exact only after a fan-out: the first write to a field whose
  last reader left asks for one frame in which nobody builds. The second asks for none.
- Bad, because a write still takes the inbox's wake lock, once a mark, to ask for a frame or to
  learn that one is owed.
- Bad, because `depend_on_field` and the `FIELD_*` constants change type before 0.2.0, and every
  caller moves in one change.
- Bad, because an application imports `<Type>Fields` to write `form.name()`.
- Neutral, because a lifecycle hook's read is recorded for a positional source and not for a
  signal or a model. It is the one place where the kind of source decides, and it decides in the
  hook's context, not in the ledger.
- Neutral, because a keyed collection inside one model is not tracked per key. A row is its own
  source.
- Neutral, because ADR-0075's derived value is a source that is also a reader. This record gives
  it the edge, the count it would compare and the fan-out pass, and decides nothing else about
  it.

### Confirmation

- **The compiler.** `ReadSignal` has no write method and `Tracked` no `DerefMut`; `Model`,
  `Field` and `ReadSignal` are `!Send`, so a field written from a worker does not compile without
  a `ModelSender`. Compile-fail fixtures in `crates/flui-view/tests/ui/`, in place of the three
  that go: `field_of_another_model_is_refused.rs`,
  `depend_on_field_takes_its_own_providers_field.rs`, `observable_field_is_not_partial_eq.rs`,
  `tracked_model_lends_no_whole_mutable_borrow.rs`, `read_signal_has_no_write.rs`,
  `observable_of_more_than_64_fields_is_refused.rs`, `a_field_does_not_cross_a_thread.rs`. The
  existing `scope_ref_exposes_no_graph` and `depend_on_inherited_fields_needs_token` stay. The
  `const` size assertions of the Targets table.
- **Clippy.** `FieldMask::erase` under `disallowed-methods` in `clippy.toml`.
- **The graph has no path to a reader's queue.** `Inner::scheduler` is a `FrameRequest`, which
  has no `schedule`, so a write cannot reach `ExternalBuildInbox::admit_batch`; no table of
  `reactive/` or of the fan-out is keyed by a hash of a reader; the scaling scenario of the first
  row fails on any work that grows with the readers.
- **Tests of `flui-view`** (`tests/signal_reads.rs`, `tests/provided_values.rs`,
  `tests/inherited_dependency.rs`, and unit tests of the ledger where a count has to be set),
  beside the rows of the table:
  `a_field_write_wakes_the_readers_of_that_field_alone`,
  `a_model_read_depends_on_the_fields_it_asked_for`,
  `a_read_inside_a_read_of_one_model_succeeds_and_a_write_inside_it_is_refused`,
  `a_tracked_update_that_panics_marks_the_fields_it_borrowed`,
  `a_reader_that_built_after_the_mark_is_not_woken_again`,
  `a_reader_that_read_out_of_order_keeps_one_edge_a_source` (a reversed order, and A, B, A),
  `two_readers_applied_in_one_drain_keep_their_own_edges` (one holds an edge to a source the
  other reads for the first time, both out of order, no write between),
  `a_write_between_a_read_and_the_end_of_its_build_half_wakes_the_reader` (from the tree
  observer after a build, and from the error view of a build that read and then panicked),
  `a_signal_read_in_a_lifecycle_hook_subscribes_nothing` (also for a hook that reads a signal
  and then writes it: nobody is woken, and the build that follows reads the new value),
  `a_reader_activated_again_runs_did_change_dependencies`,
  `a_source_released_while_marked_wakes_nobody`,
  `a_slot_released_minted_and_marked_in_one_turn_is_listed_once`,
  `a_write_before_a_frame_request_that_panics_is_built_by_the_next_frame`,
  `a_source_marked_to_saturation_wakes_every_reader_of_the_marked_fields`,
  `the_fan_out_refuses_a_read_buffer_that_was_not_applied`,
  `a_pending_mark_is_pending_build_work` (at the frame gate, at the drain's early return and at
  the build after a frame's disposals).
- **Tests that keep their names and their assertions:**
  `an_element_is_woken_by_what_its_last_build_read`,
  `what_a_state_read_when_created_wakes_its_element_after_later_builds`,
  `a_build_that_panics_before_reading_keeps_its_dependency` and
  `a_read_in_build_subscribes_through_the_production_context`. The two that keep a name and take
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
  ledger, the typed field dependency, and one rule set.
- Good, because the walk sees the readers, so a write nobody reads is known without
  `Source::read`, and a reader whose edge does not exist yet at the write is not woken without a
  count of marks.
- Bad, because that second point holds only where an edge exists from the moment of its read.
  With reads applied after the build half, a write in between walks a list its reader is not on
  yet, so this option needs either the count option 6 has, or an apply at the read with a copy of
  the previous read set for a build that unwinds (`Inner::previous_reads` today).
- Bad, because every write walks every edge of its source. A form that sets its twenty fields in
  one handler walks the model's readers twenty times; a pointer stream walks them once an event.
  A walk skipped when its fields are already pending needs the dirty list, and a rule for an
  edge added since: the state of option 6 beside the walk.
- Bad, because a write has the graph and not the tree, so the walk fills a second list, of woken
  readers, with a bound and a bit of its own to hold a reader once. In option 6 the walk runs in
  the drain and feeds the heap.
- Bad, because the walk runs in the writer's frame of the stack, an event handler, for a source
  of any size, and a derived value (ADR-0075) would be walked through at every write of any of
  its sources.

### 6. The same ledger, a marking write and a fan-out in the drain

- Good, for the reasons under Consequences.
- Good, because each part is in use elsewhere. An edge that lives on its source's list and its
  reader's list, reused in place when the reader runs again, is alien-signals' `Link`
  (`stackblitz/alien-signals@8734d386 src/system.ts:9-16`, `:51-60`), whose algorithm its README
  says Vue 3.6 ports. A write that only records what changed, with the readers found when the
  change is applied, is Compose's `SnapshotStateObserver` (`androidx/androidx@bd683627
  compose/runtime/runtime/src/commonMain/kotlin/androidx/compose/runtime/snapshots/SnapshotStateObserver.kt:41-43`,
  `:74-91`), whose token of one observation run drops the reads that run did not repeat
  (`ObservedScopeMap.kt:236`, `:262-265`): the role of this record's apply. A count on the
  source, copied to the edge at the read and compared when the reader is served, is Vue 3.5's
  `Dep.version` and `Link.version` (`vuejs/core@6eb29d34 packages/reactivity/src/dep.ts:39`,
  `:121-123`, `:162`, `effect.ts:341-347`) and Preact signals' `_version`
  (`preactjs/signals@75a56dac packages/core/src/index.ts:463`, `:475`, `:526-531`). An aspect set
  per dependent of an inherited value is Flutter's `InheritedModel` (`flutter/flutter@ae9b586f
  packages/flutter/lib/src/widgets/inherited_model.dart:219-257`), which keeps a `HashSet` per
  dependent in a `HashMap` per provider (`framework.dart:6274`) where this record keeps a `u64`
  on an edge.
- Good, because two defects those sources carry are designed out. alien-signals links a source
  again when it is read out of order and the reader is not the source's newest subscriber
  (`system.ts:62-65`); the apply of §1 keeps one edge a source in any order. Compose and
  alien-signals key or stamp by object identity in a garbage-collected heap; here a source is a
  generational slot, so a stale handle is a typed error and not a read of another value.
- Bad, because the use of the count is this record's own. Vue and Preact compare it when a
  subscriber asks whether to run again; here the fan-out compares it to skip a reader that read
  after the mark, and zeroes it, which neither does. No cited source runs that rule.
- Bad, because a write does not know its readers: the frame it asks for rests on `Source::read`,
  a set kept beside the edges it summarises.
- Bad, because 64 fields is the ceiling of a model, and nested or keyed data is another source.
- Bad, because it changes three crates' public reads before 0.2.0 and touches the build drain.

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
