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
  (slot generations), [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (how a cost is held)
- **Sources:** `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7` (3.50.1),
  `androidx/androidx@bd68362782016681b60bc8f0a8824e02e823aae1`,
  `stackblitz/alien-signals@8734d386d925025d0e99419bd9161c17b112c5ee` (3.2.1),
  `swiftlang/swift@swift-6.2-RELEASE`, and the published crates `reactive_stores` 0.4.4 and
  `dioxus-stores` 0.7.10, cited inline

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
| The drain's absorb then hashes each reader three more times and reads its depth from the tree | `owner/external_build_inbox.rs:146`, `owner/build_owner/build_pass.rs:981-996` |
| The inbox is three `CrossThreadMutex` fields, and a signal write on the owner thread passes through them: the "Not" column of "State only the owner thread touches" | `owner/external_build_inbox.rs:164-166` |
| An inherited read is one 48-byte `Edge` on two intrusive lists, entered without a hash; a provider that changed walks its list and pushes each dependent on the dirty heap at the depth the edge carries | `owner/inherited_dependencies.rs:47-65`, `:122-171`, `owner/element_owner.rs:492-516` |
| Reset on build, and "a build that unwound keeps its reads", are written once in each registry | `reactive/mod.rs:698-730`, `:759-795`; `owner/build_owner/build_pass.rs:620-639` |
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

- One owner for "who reads what". Two registries are a rule written twice (reset on build, the
  reads of an unwound build, the order peers rebuild in), and "Recurring defects" lists both the
  copy that misses its source and the rule held twice.
- State only the owner thread touches is `Rc` with `RefCell` (ADR-0323 §1). A signal write is such
  state and takes no lock.
- A write is one committed step before any code the graph does not own runs (ADR-0287). A step
  that cannot stop part-way needs no rule for the prefix it leaves.
- A write costs the same for 6 readers and for 600. The readers are computed once per drain,
  where the tree is at hand.
- No hash and no allocation in a read, a write or a fan-out whose shape did not change, and a
  model of F fields is one allocation.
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
5. **One ledger of edges with field masks, a write that marks its source, and a fan-out in the
   drain.** A signal, a model and a publishing element are sources of one arena; a read is one
   edge carrying the fields it named.

## Decision

Chosen option: 5, because it is the only one with a single owner for a read, a write whose cost
does not depend on its readers, and a field dependency the compiler checks. It is the build
owner's ledger taken to its end: that ledger already holds an inherited read as an edge on two
lists with a field mask, and a signal read is the same edge with another kind of source.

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

Outside `flui-view` a `FieldSet` is still only `NONE` or `ALL`. `FieldMask::erase` becomes
`#[doc(hidden)]` for the graph's crate, as `Signal::from_slot` is, and no public function takes
a `FieldSet`.

**The ledger** is the graph's, one per presentation, in `flui_view::reactive`, private to the
crate:

```rust
/// A signal, a model, or an element that publishes to its subtree.
struct Source {
    /// `None` for a publishing element, whose values are its element's.
    value: Option<Rc<RefCell<dyn Any>>>,
    owner: Option<ElementId>,
    /// Whether what a reader finds depends on where the reader stands.
    positional: bool,
    /// Its readers, in the order each first read it.
    first: EdgeAt,
    last: EdgeAt,
    readers: u32,
    /// The fields written since the last fan-out.
    dirty: FieldSet,
    /// The ledger's clock at the last mark.
    marked_at: Stamp,
    /// The apply that last indexed this source, and the edge it found: see "After the build".
    indexed: (Stamp, EdgeAt),
}
const _: () = assert!(size_of::<Source>() <= 64);

/// What one reader reads from one source.
struct Edge {
    source: SourceAt,          // u32; `SourceAt::ABSENT` for a lookup that found no provider
    read_at: Stamp,            // u32: the clock when the reader's last build was applied
    reader: Reader,
    build: FieldSet,           // the fields its latest build read
    lifecycle: FieldSet,       // the fields a lifecycle hook read
    next_of_reader: EdgeAt,
    previous_of_source: EdgeAt,
    next_of_source: EdgeAt,
}
const _: () = assert!(size_of::<Edge>() <= 48);

enum Reader { Element(ElementId) }
```

`Source` slots are minted through `GenSlots` (ADR-0313), as signal slots are today. A reader's
list starts at its element's slot in a dense table, a source's list at the source: a read, a
write and a fan-out hash nothing. `InheritedDependencies`, `Membership`, `Inner::element_reads`,
`Node::element_readers` and `Inner::previous_reads` are deleted. The edge has four spare bytes:
the kind of a layout or paint reader goes there when the render drivers of ADR-0085 §3 exist,
with one more variant of `Reader` and one more arm of the fan-out.

**A read** in `build` is recorded, not applied. The sink of the building element appends
`(source, fields)` to the drain's read buffer, the `Vec` that carries inherited reads today
(`DependentRecord`); a read of the source just read adds its fields to that record. The buffer
keeps its room between builds. A signal read names `FieldSet::ALL`.

**After the build** the drain applies the buffer to the reader's edges, in one place for every
kind of source:

- A build that completed resets `build` on each of the reader's edges, records its reads, and
  drops each edge left with no field. A read is matched to the edge after the last one matched,
  so a build that reads what its last build read, in that order, walks its list once. The first
  read out of order writes each remaining edge into its source's `indexed`, once, and the reads
  after it find their edge there: an apply costs the reader's edges plus its reads, in any
  order, and a reader holds one edge a source.
- A build that unwound says nothing about what the element reads: its reads are added and
  nothing is reset or dropped.
- Each applied edge takes `read_at` from the ledger's clock.

An edge of a signal or a model ends when its reader builds without reading it, when the reader
unmounts, or when the source is released. An edge of a positional source also ends when its
reader is deactivated, and what a lifecycle hook read stands until the reader unmounts.

**A write** marks its source and schedules nobody:

```rust
impl Ledger {
    /// `fields` of `source` changed. Returns whether the dirty list was empty.
    fn mark(&mut self, source: SourceAt, fields: FieldSet) -> bool {
        let first = self.dirty.is_empty();
        let entry = &mut self.sources[source];
        if entry.dirty.is_empty() {
            self.dirty.push(source);
        }
        entry.dirty |= fields;
        entry.marked_at = self.clock.tick();
        first
    }
}
```

A write that changed nothing (an equal `set_if_changed`, a provider with no changed field) does
not call it. The dirty list holds a source once and keeps its room. Every mark advances the
build premise, one atomic step, as an admitted batch does today. The mark that fills an empty
list asks for one frame; a later mark asks for none unless the inbox says a wake is still owed
(one atomic load). The graph holds no `ExternalBuildScheduler`: the inbox stays for
`RebuildHandle` and for requests from other threads, whose `UiCommand::SignalWrite` runs on the
owner thread and ends in the same `mark`.

**The fan-out** runs in the drain's absorb (`BuildOwner::absorb_mid_drain_inbox`), which already
runs before every pop. For each dirty source it clears `dirty`, then walks the source's edges. An
edge whose fields meet the written ones and whose `read_at` is before the source's `marked_at`
wakes its reader; a reader that read after the mark has seen the value. A woken element goes
through the routine an inbox id goes through: `mark_needs_build`, its reasons merged
(`SignalChange` for a signal or a model, `DependencyChange` and a pending
`did_change_dependencies` for a positional source), its depth read from the node the routine
already touches, and the re-entry budget for an element that built in this drain. The edge
carries no depth, so a reader moved by a `GlobalKey` is queued where it stands.

Every question the owner answers about pending build work counts a dirty source:
`has_dirty_elements`, the drain's idle test, and `pending_rebuild_reasons`, which reads the
element's edges against the dirty sources.

**A value is lent shared to reads and alone to a write.** A read clones the source's `Rc` out of
the graph's borrow and takes `try_borrow`; a write takes `try_borrow_mut`. A read inside a read
of the same source succeeds, which two fields of one model need. A write inside a read, or
anything inside a write, of the same source is `SignalError::Reentrant`, as today. A source
released while lent leaves the arena at once, and its value drops when the loan ends.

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
    // try_read, try_with: the `Result` forms, as on `Signal`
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
  `set_if_changed` is the form that compares (ADR-0074 §5.7).
- **`Signal<T>` is a source read and written whole.** Its type, its methods and
  `SignalWriteExt` stay; its reads record `ALL` and its writes mark `ALL`.
- **A model is created where a signal is**: `ctx.model(value)` in `create_state`, owned by the
  element and released with it, with the `try_` and `Reactive` forms a signal has.
  `SignalError::CreatedDuringBuild` and `WrittenDuringBuild` apply unchanged.
- **A field that is a struct is one bit.** A model inside a model is a `Model<Inner>` field: a
  `Copy` handle with its own source. A row of a list is its own `Model` or `Signal`
  (ADR-0074 §5.6), not a keyed path inside one.
- **A widget input is `impl Into<ReadSignal<T>>`.** The widget reads it in `build` and has no
  way to write it. `Model`, `Field` and `ReadSignal` are `ViewValue` (ADR-0448 §2), compared by
  slot and field, as `Signal` is by slot.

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
  `changed_fields` with no borrow of the graph held, then calls `mark` with it, and
  `Publication::publish` with the bits of the values that changed. `ElementOwner::notify_dependents`
  is deleted. The dependents are woken by the fan-out before the next pop, which is before any
  of them builds: they stand below the provider.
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
- **The mapping decisions of ADR-0074 §5.5 stand and are stated once, in §1:** the fields of a
  build stand until the element's next build (Flutter keeps them until the element is
  deactivated, `flutter/flutter@ae9b586f packages/flutter/lib/src/widgets/framework.dart:4826-4830`),
  the fields of a lifecycle hook until it unmounts, and a build that unwound keeps what it had.

### §4 Failure paths

- **User code never runs under the graph's borrow.** A read or a write closure runs on a lent
  value; `changed_fields`, `PartialEq` and `update_should_notify` run before `mark`; a replaced
  value drops after `mark`, under its own containment (ADR-0281). A write's trail entry
  (ADR-0496) and its `tracing` event are emitted after `mark`, with the count `Source::readers`
  keeps. The fan-out runs no code the graph does not own, and emits its events after the last
  dirty source is cleared.
- **A read whose closure panics** is recorded before the panic resumes, with the fields read so
  far, so a recovered build can be woken by a later write (ADR-0074 §5.3).
- **A write whose closure panics** commits what it changed: the value stays as the closure left
  it, the fields `Tracked` lent mutably (the whole value for `Signal::update`, the one field for
  `Field::update`) are marked, and the first panic resumes. `mark` is two stores and a push
  into kept room, so no panic can leave a part of the readers invalidated. `set_if_changed`
  whose comparison panics commits and marks nothing.
- **A frame request that panics** is contained where it is today
  (`ExternalBuildInbox::request_frame_contained`): the source stays on the dirty list, the wake
  stays owed, and the next mark or request retries it.
- **A reader or a source that leaves while a mark is pending.** An unmounted reader has no edge
  when the fan-out runs. A released source is cleared, and a dirty-list entry whose source is
  clean is skipped, which also covers a slot minted again in between. A graph that closes drops
  its dirty list with its sources, and a later write is `SignalError::OwnerClosed`.
- **A reader woken more than once** is one build: the drain merges the reasons. A reader that
  built after the mark is not woken (`read_at`), so a subtree mounted in the pop that wrote
  does not build twice.
- **The clock** is a `u32` that ticks once a mark and saturates. The first fan-out that empties
  the dirty list after the clock passes half its range sets every edge's `read_at` and every
  source's `marked_at` to zero and restarts the clock: one walk of the edges per two billion
  marks, and no comparison crosses a wrap. A source marked by a saturated clock wakes every
  reader of the marked fields, seen or not, so two billion marks with no drain between them
  cost builds and lose none.
- **Exhaustion.** A source slot whose generations are spent closes at its release (ADR-0313). An
  `EdgeAt` is a `u32` and `u32::MAX` ends a list; the ledger's existing `BUG:` invariant holds
  that a tree has fewer reads, which 48 bytes an edge puts at about 200 GB. A struct of more than
  64 fields does not derive. The dirty list is bounded by the live sources and the read buffer
  by the reads of one build.
- **Re-entrancy.** A read inside a read of one source succeeds. A write inside a read or a write
  of the same source is `SignalError::Reentrant`. A write while any element of the UI runtime
  builds is `WrittenDuringBuild` (ADR-0074 §5.2), and a provider marks its source from its own
  update or its own `provide`, while no other element builds: no source is marked between a
  reader's read and the apply that records it.
- **The absorb budget** holds as it does for inbox ids: a reader that built in this drain and is
  woken again spends it, and a capped reader goes to the drain's leftover and the next frame.

### Targets

The tests are named as the change that builds each section adds them; those marked existing
are on `main`. Counts are held by `flui_testing::perf::Baselines` (ADR-0396), and instructions
are counted by `perf.yml` on request.

| Target | Bar | Held by |
|---|---|---|
| A write, for any number of readers | 0 allocations, and the same instructions at 6 readers and at 600 (`hold_scaling`'s 5%) | `perf_scaling_a_write_costs_the_same_for_any_number_of_readers` (`flui-view` `perf`) |
| A burst of writes | 1 000 writes to one source in one turn: 1 frame request, 1 build of its reader, 0 allocations | `a_thousand_writes_in_one_turn_ask_for_one_frame_and_build_once` (`flui-view` `tests/signal_reads.rs`) |
| Fan-out to 600 readers, the "setting read by 3×200 cells" of ADR-0074 §8.1 | 1 200 elements built, as today; the change and its frame cost at most the instructions of one `setState` on the readers' parent; the bench's release median at most 1.00 of that variant's (1.06 on 2026-12-25) | `perf_a_signal_of_600_readers_costs_no_more_than_set_state_on_their_parent` (`flui-widgets` `perf`); `signals_rebuilds` |
| A build that reads what its last build read | 0 allocations, one walk of its edges | existing `rebuilding_element_with_unchanged_signal_dependencies_asks_the_heap_for_nothing`; instructions of `perf_rebuilding_a_reader_of_eight_sources` |
| Twenty fields of one model read by one element | 1 edge; the model is 1 allocation, a field none | `twenty_fields_of_one_model_are_one_edge_and_one_allocation` |
| The 20-field form, one keystroke | 4 elements built, as with twenty signals (ADR-0074 §8.1); the Save cell holds 1 edge where it held 20 | `perf_a_keystroke_in_a_form_of_twenty_fields_builds_its_field_and_its_reader` |
| 10 000 rows, each reading its own signal | at most 48 bytes of ledger an edge and 4 an element slot, and no hash table that grows with the rows; one changed row builds 2 elements | `a_read_keeps_one_edge_of_room`; existing `perf_scaling_a_rebuild_of_one_element_costs_the_same_on_any_tree_size` |
| A clean frame over 10 000 mounted readers | no element built, 0 allocations, and the same instructions over 100 readers and over 10 000 (`hold_scaling`'s 5%) | `perf_scaling_a_clean_frame_costs_the_same_over_any_number_of_readers`; the bench's idle row (4.14 µs in ADR-0074 §8.1) |
| Sizes | `Edge` at most 48 bytes, `Source` 64, `Model<M>` 12, `Field<M, T>` 24, `ReadSignal<T>` 24 | a `const` assertion beside each type |
| A provider that changed | the work counts of the two existing scenarios equal their files | `perf_scaling_an_inherited_change_rebuilds_only_its_dependents`, `perf_scaling_a_published_value_change_rebuilds_only_its_readers` |
| Field reads of `MediaQuery` and `Theme` | every assertion of the two acceptance files holds unedited | `crates/flui-widgets/tests/media_query_fields.rs`, `packages/flui-material/tests/theme_fields.rs` |
| Code size | a field read is compiled per value type, not per field: the gallery's size stays inside the `size` job's 2% | the `size` job on the branch |

The fan-out row is the one a measurement can refuse. If the ledger and the marking write do not
reach it, this record is revised before §2 is built on them.

### Migration, and what this record would replace

Three changes, each complete by "A replacement finishes in its own change":

1. **§1, and the sources of §3.** `InheritedDependencies` moves into the graph and takes slot
   sources; publishing elements take sources and mark them; the sink takes `FieldSet`; a write
   marks, the absorb fans out, values are lent shared. `Membership`, the two reader tables, the
   graph's scheduler handle and `notify_dependents` go. No public signature changes but
   `ReaderSink::subscribe`, which only `flui-view` implements. The rows of the table that name
   no model are measured here.
2. **§2.** `Observable`, `FieldOf`, `Model`, `Field`, `ReadSignal`, `Fields`, `Tracked` and the
   two write traits are added, with `ctx.model`. Nothing is replaced.
3. **The field reads of §3.** `depend_on_field` changes its signature and `depend_on_fields` is
   added; `InheritedData`, `field_mask_diff` and the `FieldMask` constants are deleted. Their
   users move in the same change: in `flui-view` the 13 accessors and `depend_on_fields` of
   `environment/media_query.rs` and `RenderObjectContext::depend_on_field`
   (`view/render.rs:141`); in `flui-widgets` `text/text.rs:301`, `overlay/placement.rs:83` and
   `app/widgets_app.rs:302`; in `flui-material` `theme.rs:108-125` and `material.rs:214`; the
   derive and its README row in `flui-macros`; the fixtures
   `depend_on_field_takes_its_own_providers_mask`, `field_mask_erase_is_private` and
   `inherited_data_field_is_not_partial_eq`; and the sections of
   `crates/flui-view/ARCHITECTURE.md` that describe two registries.

Accepted, this record would supersede:

- ADR-0074 §5.2 for how a read is recorded and when it ends (its first two bullets and its
  last), §5.3 for how a write reaches its readers (the diagram, the first two bullets, the
  re-entrancy bullet for a read inside a read, and "durably enqueued as one batch" in the unwind
  bullet), §5.5 in full, the account of how readers are scheduled in §5.10 and §8.1, and the
  first Negative of §6. §5.1, §5.4, §5.6 to §5.9, the guidance of §5.10 and the build-time
  refusals of §5.2 stay.
- ADR-0085 §2 for `ReaderSink::subscribe` and for the list of handles in `read_scope`, which
  gains `FieldSet`, `FieldMask`, `Observable`, `FieldOf`, `Model`, `Field`, `ReadSignal` and
  `Fields`. Its §4 is not accepted and is not superseded: §1 gives its phase-typed reader a
  place, and its marking rule and guards wait for the drivers of its §3.
- ADR-0187 and ADR-0448 §2 keep their decisions; their texts are revised to name this ledger
  and the three new handles.

Until §1 to §3 are built, `docs/gaps.md` lists them under "Accepted ADR sections not built yet".

### Consequences

- Good, because one structure and one rule set answer who reads a signal, a field and an
  inherited value, and the next kind of reader or source adds a variant.
- Good, because a write is two stores and a push: no lock, no allocation, no copy of the
  readers, and nothing for a panic to interrupt.
- Good, because a model of twenty fields is one allocation and one source, and a reader of all
  twenty holds one edge.
- Good, because a field read and a field write are tied to their bit by `FieldOf`, where today
  13 accessors pair a mask with a closure by hand.
- Good, because the catalogs can take `ReadSignal<T>` inputs that cannot write.
- Bad, because a read is applied after its build, not at the read: the ledger does not show a
  build's reads until that build returns. Nothing can write in between (`WrittenDuringBuild`),
  and the inherited half has always worked this way.
- Bad, because a provider's dependents are queued at the next pop of the drain and not inside
  the provider's update. The order of builds is the same; a reader of the code finds the wake
  in the absorb.
- Bad, because `depend_on_field` and the `FIELD_*` constants change type before 0.2.0, and every
  caller moves in one change.
- Bad, because an application imports `<Type>Fields` to write `form.name()`.
- Neutral, because a keyed collection inside one model is not tracked per key. A row is its own
  source.
- Neutral, because ADR-0075's derived value is a source that is also a reader. This record gives
  it the edge and the fan-out pass and decides nothing else about it.

### Confirmation

- **The compiler.** `ReadSignal` has no write method and `Tracked` no `DerefMut`. Compile-fail
  fixtures in `crates/flui-view/tests/ui/`, in place of the three the migration removes:
  `field_of_another_model_is_refused.rs`, `depend_on_field_takes_its_own_providers_field.rs`,
  `observable_field_is_not_partial_eq.rs`, `tracked_model_lends_no_whole_mutable_borrow.rs`,
  `read_signal_has_no_write.rs`, `observable_of_more_than_64_fields_is_refused.rs`. The `const`
  size assertions of the Targets table.
- **The graph names no lock and no inbox.** `Inner::scheduler` is deleted, so a write
  has no path to `ExternalBuildInbox::admit_batch`; the scaling scenario of the first row fails
  on any work that grows with the readers.
- **Tests of `flui-view`** (`tests/signal_reads.rs`, `tests/provided_values.rs`,
  `tests/inherited_dependency.rs`), beside the rows of the table:
  `a_field_write_wakes_the_readers_of_that_field_alone`,
  `a_model_read_depends_on_the_fields_it_asked_for`,
  `a_read_inside_a_read_of_one_model_succeeds_and_a_write_inside_it_is_refused`,
  `a_tracked_update_that_panics_marks_the_fields_it_borrowed`,
  `a_reader_that_built_after_the_mark_is_not_woken_again`,
  `a_reader_that_read_out_of_order_keeps_one_edge_a_source`,
  `a_source_released_while_marked_wakes_nobody`,
  `a_write_before_a_frame_request_that_panics_is_built_by_the_next_frame`,
  `the_clock_restarts_without_losing_a_wake`,
  `a_saturated_clock_wakes_every_reader_of_the_marked_fields`,
  `a_pending_mark_is_pending_build_work`.
- **Tests that keep their names and their assertions:**
  `an_element_is_woken_by_what_its_last_build_read`,
  `what_a_state_read_when_created_wakes_its_element_after_later_builds`,
  `a_build_that_panics_before_reading_keeps_its_dependency`,
  `a_build_that_unwinds_keeps_its_previous_read_set`,
  `changing_read_sets_preserves_peer_rebuild_order` and
  `a_read_in_build_subscribes_through_the_production_context`.
- **CI.** The fixed gate runs the tests and the counts; `gh workflow run Perf --ref <branch>`
  counts the instructions of the scaling and fan-out rows, and `gh workflow run CI --ref <branch>`
  runs the `size` job.

## Pros and cons of the options

### 1. Keep two registries and tune each in place

- Good, because nothing public moves, and the last two tunings worked: a rebuild with unchanged
  reads asks the heap for nothing, and batching took the 600-reader write from 1.77 ms against
  1.01 for `setState` (dev profile) to 0.68 against 0.64 (release).
- Bad, because a write stays linear in its readers, with two copies of the list, a lock and
  four hash operations a reader, on state only the owner thread touches.
- Bad, because every rule is held twice, and layout readers and derived values would each be
  written twice more.
- Bad, because the form stays twenty slots, and `depend_on_field` keeps a mask the compiler
  cannot tie to its read.

### 2. A derive that expands to one signal per field

- Good, because it is additive and small: the derive writes a struct of `Signal<T>` and the
  graph does not change.
- Bad, because a model of F fields is F allocations, F slots and F reader sets, and a reader of
  all of them holds F edges.
- Bad, because a whole-value read or replacement is F operations with no single commit, so a
  reader can be woken between two fields of one logical write.
- Bad, because it leaves the two registries and the provider masks as they are.

### 3. A registrar per object, keyed by field path

- Good, because it is the shape with the most users. Swift's `@Observable` macro writes
  `access(keyPath:)` and `withMutation(keyPath:)` around each stored property (SE-0395), and
  Leptos and Dioxus derive typed field accessors for a store.
- Good, because a path reaches into nested and keyed data, which a 64-bit mask does not.
- Bad, because each implementation pays a table per object. Swift's registrar keeps
  `[AnyKeyPath : Set<Int>]` (`swiftlang/swift@swift-6.2-RELEASE
  stdlib/public/Observation/Sources/Observation/ObservationRegistrar.swift:75`).
  `reactive_stores` 0.4.4 keeps `FxHashMap<StorePath, StoreFieldTrigger>` behind
  `Arc<RwLock<_>>`, its path a `Vec`, takes the write lock to find a trigger, and never calls
  its `remove` (`src/lib.rs:294`, `:321`, `:546`, `src/path.rs:3`, `src/store_field.rs:135`).
  `dioxus-stores` 0.7.10 keeps a tree of `HashMap<PathKey, SelectorNode>`, each node with a
  `HashMap` of subscribers (`src/subscriptions.rs:12-14`).
- Bad, because Swift's tracking fires once: `withObservationTracking` calls `onChange` "on the
  first change" (SE-0395), so the reader registers again after every change, where a FLUI edge
  stands until the reader stops reading.
- Bad, because the provider half would still be a second registry: a registrar belongs to a
  value, and an inherited value is found by where the reader stands.

### 4. Versions pulled at build time, with no reader lists

- Good, because a write is one increment and no edge is stored on the source's side.
- Bad, because something has to ask every mounted reader each frame. An idle frame over a list
  of 10 000 cost 4.14 µs in ADR-0074 §8.1 and would cost a pass over 10 000 readers.
- Bad, because FLUI rebuilds elements from a dirty heap: a pull model fits a tree that is
  rebuilt from its root and diffed.

### 5. One ledger of edges with field masks, a marking write and a fan-out in the drain

- Good, for the reasons under Consequences.
- Good, because each part is in use elsewhere. An edge that lives on its source's list and its
  reader's list, reused in place when the reader runs again, is alien-signals' `Link`
  (`stackblitz/alien-signals@8734d386 src/system.ts:9-16`, `:51-60`), whose algorithm Vue 3.6
  ports; Vue 3.5 moved to such lists with version counts and measured 56% less memory on its
  own case. A write that only records what changed, with the readers found when the change is
  applied, is Compose's `SnapshotStateObserver` (`androidx/androidx@bd683627
  compose/runtime/runtime/src/commonMain/kotlin/androidx/compose/runtime/snapshots/SnapshotStateObserver.kt:41-43`,
  `:74-91`), and its token per read is this record's `read_at` (`ObservedScopeMap.kt:172-173`,
  `:262-265`). An aspect set per dependent of an inherited value is Flutter's `InheritedModel`
  (`flutter/flutter@ae9b586f packages/flutter/lib/src/widgets/inherited_model.dart:219-257`),
  which keeps a `HashSet` per dependent in a `HashMap` per provider (`framework.dart:6274`)
  where this record keeps a `u64` on an edge.
- Good, because two defects those sources carry are designed out. alien-signals links a source
  again when it is read out of order and the reader is not the source's newest subscriber
  (`system.ts:62-65`); the apply of §1 keeps one edge a source in any order. Compose and
  alien-signals key or stamp by object identity in a garbage-collected heap; here a source is a
  generational slot, so a stale handle is a typed error and not a read of another value.
- Bad, because 64 fields is the ceiling of a model, and nested or keyed data is another source.
- Bad, because it changes three crates' public reads before 0.2.0 and touches the build drain.

## More information

- The question this record answers: [flui#1254](https://github.com/vanyastaff/flui/issues/1254),
  and ADR-0074 §5.5, which keeps two registries and names their unification as open.
- Swift: [SE-0395 Observability](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0395-observability.md),
  read on 2026-12-27, sections "Proposed solution" and "`withObservationTracking(_:onChange:)`".
- Compose: `androidx/androidx@bd68362782016681b60bc8f0a8824e02e823aae1`, the two files cited
  above.
- alien-signals 3.2.1: `stackblitz/alien-signals@8734d386d925025d0e99419bd9161c17b112c5ee
  src/system.ts`; its README names the port to Vue 3.6
  ([vuejs/core#12349](https://github.com/vuejs/core/pull/12349)); the author's
  [design notes](https://gist.github.com/johnsoncodehk/59e79a0cfa5bb3421b5d166a08e42f30) give
  the reuse of a link by a tail pointer. Vue 3.5's move to linked edges and version counts, with
  its memory figure (1 426 kB to 631 kB): [vuejs/core#10397](https://github.com/vuejs/core/pull/10397).
- Leptos and Dioxus: the crates.io tarballs of `reactive_stores` 0.4.4 (2026-12-04) and
  `dioxus-stores` 0.7.10 (2026-11-27), at the lines cited.
- Flutter 3.50.1: `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7`,
  `packages/flutter/lib/src/widgets/inherited_model.dart`, `framework.dart` and
  `media_query.dart:49`, `:1309`, `:1656` (`MediaQuery` as an `InheritedModel` of aspects).
- FLUI's own measurements: ADR-0074 §8.1 (2026-09-22, and the fan-out rows of 2026-12-25), from
  `cargo bench -p flui-widgets --bench signals_rebuilds`.
- Revisit when a model needs more than 64 fields or per-key tracking inside one value, which is
  the case for a path-keyed table beside the mask (option 3); when ADR-0075 is accepted, which
  adds a source that reads; and when the render drivers of ADR-0085 §3 are accepted, which add
  the layout and paint readers of its §4 to `Reader`.
