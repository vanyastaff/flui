# ADR-0419: A COM object of the Win32 host is `Send + Sync` and keeps owner state in a slot of its thread

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0327](ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md)
  §1 and §5 step 7 only (that `OwnerSlot` is deleted with `OwnerCell` and `OwnerMap`: it stays
  for the users §3 names);
  [ADR-0082](ADR-0082-platform-api-contract-crate.md) §4 only (its last clause, "and `OwnerSlot`
  is deleted"); [ADR-0097](ADR-0097-no-process-global-state-gate.md) §2 only (its list of
  permanent global state gains one named entry, the owner-thread value table `OWNER_VALUES`)
- **Related:** [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §1, §3 and §5 (owner-local shapes, the ban on wrappers that assert `Send`, a lock only where
  two threads meet), [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md)
  and [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (user code
  dropped under containment), [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) §16
  (every COM method is an `os_entry`)
- **Sources:** `microsoft/windows-rs@ac9f713` (tag `101`), the `#[implement]` documentation as
  published in `windows-implement-0.101.0` (`src/lib.rs:36-38`)

## Context and problem statement

`flui-native` implements eight COM objects with `windows-core`'s `#[implement]`: the drag
source's data object, format enumerator and drop source and a window's drop target
(`drag/windows/com.rs`), the TSF text store (`text/windows/tsf/document.rs`) and input scope
(`tsf/input_scope.rs`), the DirectManipulation viewport handler
(`input/windows/direct_manipulation.rs`) and the font fallback's analysis source
(`fonts/windows.rs`). Five of them held the window thread's state directly:

| Object | Owner-thread state it held | Why that state cannot cross |
|---|---|---|
| `SourceData` | `RefCell<Option<OsDragProvider>>` | the provider is the application's `FnMut`, not `Send` (ADR-0323 §4) |
| `WindowDropTarget` | `Cell`s beside the window's delivery and transfer | the cells are read and written by every drag event |
| `TsfStore` | `Rc<DocumentState>` | the application's text store behind `Rc<RefCell<_>>` |
| `Handler` | `Rc<RefCell<Vec<ViewportReading>>>` | a queue the window's pump drains |
| `FormatList` | `Rc<[u16]>` and a `Cell<usize>` index | plain data, in a shape only one thread may touch |

Nothing proved that only the window's thread called them. Withholding `IAgileObject` makes COM
marshal a call that arrives through a marshaled interface, and nothing more: a client in the
multithreaded apartment that holds the raw pointer calls and releases on its own thread.
windows-rs 0.101 states this as a bound: "Implementations must be `'static + Send + Sync`:
interfaces can outlive their creator, COM calls may overlap, and another thread may release the
final reference. `Agile = false` does not enforce thread affinity in the MTA." With 0.62 the five
objects compiled and were unsound for such a client; with 0.101 they do not compile.

ADR-0327 §1 decided that `OwnerSlot`, the key into an owner thread's table, is deleted once
every window is owner-local. Where does a COM object keep state that belongs to one thread, when
its type has to be `Send + Sync`?

## Decision drivers

- No `unsafe impl Send` or `Sync` (ADR-0323 §3): the compiler proves what crosses.
- A destructor of the application (a drag provider's captures, a text store) never runs on a
  thread other than the one that made it, and never unwinds out of `IUnknown::Release`
  (ADR-0281).
- Owner-thread state holds no lock (ADR-0323 §5): TSF and OLE re-enter the objects from inside
  their own calls, where a lock deadlocks and a `RefCell` gives a typed outcome.
- A client that follows COM's rules pays nothing, and one that does not gets an error it can
  read, not undefined behaviour.
- The form compiles against windows-rs 0.62 and 0.101 alike, so the dependency moves when its
  other users do.

## Considered options

1. The object holds a key; the state stays in its thread's table (`ComState` over `OwnerSlot`).
2. `unsafe impl Send + Sync` on the object, with a thread check in each method.
3. `unsafe impl Send + Sync` on the argument that the single-threaded apartment marshals.
4. Thread-safe state throughout: `Arc<Mutex<_>>` for everything an object holds.
5. The object posts a foreign call to its owner thread and waits for the answer.
6. Hand-written vtables in place of `#[implement]`.
7. Agile objects: `IAgileObject` and the free-threaded marshaler on every object.

## Decision

Chosen option: 1. It is the one option where no destructor can run on the wrong thread, no
`unsafe` asserts a thread, and owner state keeps its `Rc` and `RefCell` shapes.

### §1. Every COM object the host implements is `Send + Sync`

Each `#[implement]` type in `flui-native`'s sources carries
`static_assertions::assert_impl_all!(T: Send, Sync)` beside it, the objects of its tests
included. An object that holds a `ComState` withholds `IAgileObject` (`Agile = false`), so COM
marshals another apartment's call to the owner instead of handing it a call that is refused.

### §2. Owner-thread state is a `ComState`; plain data is thread-safe

```rust
// crates/flui-native/src/owner/windows/com_state.rs
pub(crate) struct ComState<T: 'static>(OwnerSlot<Rc<T>>);
impl<T: 'static> ComState<T> {
    pub(crate) fn new(state: Rc<T>) -> Self;
    pub(crate) fn get(&self) -> windows_core::Result<Rc<T>>; // RPC_E_WRONG_THREAD elsewhere
}
```

What crosses a thread is the slot's key, a `u64`, which is `Send + Sync` by its type. The value
never leaves the table of the thread that made it. A method that needs the state asks for it
first and returns `RPC_E_WRONG_THREAD` on any other thread, before it reaches that state. The
drop target answers `DROPEFFECT_NONE` before it can refuse; any other out-parameter is left as
the caller passed it, as on every failed `HRESULT`. A method that needs no owner state (a data
object's format questions and its identity format, the drop source, the format enumerator, the
viewport handler, the text store's stubs) answers any thread.

State that is plain data is held in a thread-safe form and takes no slot: the format
enumerator's `Arc<[u16]>` with an `AtomicUsize` index, claimed in one `try_update` so two
threads never hand out one format, and the viewport handler's `mpsc::Sender<ViewportReading>`,
whose receiver the viewport's owner drains after each `Update`. These are the places two threads
can meet (ADR-0323 §5), and neither is a lock the owner can re-enter.

This differs from the wrappers ADR-0323 §3 bans (`send_wrapper`, `fragile`). Those move the
value itself to the other thread behind an `unsafe impl` and panic when it is touched or dropped
there. Here the bound is COM's, the value stays where it was made, the refusal is an `HRESULT`
the caller reads, and there is no `unsafe impl`. `ComState` is `pub(crate)` and has no use
outside an `#[implement]` type.

### §3. `OwnerSlot` is not deleted

`OwnerCell` and `OwnerMap` go with their last user, as ADR-0327 decided. `OwnerSlot` and its
thread-local table `OWNER_VALUES` stay in `owner/slot.rs`, and two users are meant to keep them:

- `ComState`, on the Win32 host;
- `OwnerWeak`, the weak reference to an owner-thread value that a `Send` handle or a queued
  request carries back to its owner (`OpenedWindow`, a queued close).

Every other holder at this record's date (callback, handler, hook and journal slots of the
delivery, the signal's platform slot, `OleTransfer`'s owner, the headless, Android and web
hosts' slots) is transitional: it leaves as its structure becomes owner-local under ADR-0327
§5, and `docs/gaps.md` carries it until then, a holder ADR-0327 names no step for included. A
new structure of a host holds its state directly and takes no slot.

`OWNER_VALUES` is a thread's table of its own values, reached only by that thread and only
through a slot's key. ADR-0097 §2 lists the permanent classes of global state and none fits a
per-thread value table, so this record adds the one entry by name: `OWNER_VALUES` is permanent
as the storage of `ComState` and `OwnerWeak`. No other `thread_local!` follows from it.

### §4. A release on another thread runs no destructor there

A slot dropped on a thread other than its owner's leaves its key in the owner's orphan list.
The owner drops the value, under containment, the next time it makes or reads any slot (on the
Win32 host: the next COM call that asks for state, the next object made, a window's next
delivery while the delivery holds slots). A value still in the table when the thread exits is
leaked, since its destructor could reach thread-locals already destroyed. So a foreign last
release delays the state's destructor to the owner's next slot use and never moves it, and an
owner that never uses a slot again leaks that state. No wake is sent for it. A client that
releases through a marshaled interface releases on the owner thread, where the slot's drop runs
the destructor at once; the delayed case needs a client that was handed a raw pointer across
apartments, and a wake for it would give every slot table a `Doorbell` to serve a caller that
already broke COM's rule. `CoDisconnectObject` does not help either: it cuts marshaled proxies,
not a raw pointer.

### Consequences

- Good, because the five objects no longer read `Cell` and `Rc` state from a thread the type
  system never saw, and windows-rs 0.101's bound is met without `unsafe`.
- Good, because a provider's captures and a text store are dropped on their own thread, under
  containment, on every path: release on the owner, release elsewhere, release while the
  provider is leased out.
- Good, because the same sources compile against windows-rs 0.62 and 0.101.
- Bad, because the refusal is a run-time check, the lower rung of ADR-0303, at the one seam
  where the compiler cannot name the caller's thread.
- Bad, because each stateful COM call pays one table lookup, an `Rc` clone and an uncontended
  lock of the orphan list.
- Bad, because state released by a misbehaving client on another thread waits for the owner's
  next slot use, and leaks if there is none.
- Neutral, because `OwnerSlot` keeps existing; ADR-0327's removal of it from host structures
  stands.

### Confirmation

- The compiler: `assert_impl_all!(…: Send, Sync)` beside `SourceData`, `FormatList`,
  `DropSource`, `WindowDropTarget`, `TsfStore`, `SingleScope`, `Handler` and `Sample` and beside
  each `#[implement]` type of the crate's tests, with no `unsafe impl Send` or `Sync` on any of
  them.
- `a_value_whose_slot_dropped_elsewhere_is_dropped_at_the_owners_next_use` (`owner/slot.rs`, on
  every host) for §4's bound; the leak at thread exit has no test.
- `a_com_objects_state_answers_its_own_thread_and_refuses_another` and
  `state_released_on_another_thread_is_dropped_by_its_owner` (`owner/windows/com_state.rs`).
- `a_drag_object_called_on_another_thread_is_refused`, through the raw pointer on another
  thread: the data object refuses `GetData` and answers `QueryGetData`, `EnumFormatEtc` and the
  enumerator's `Next`; the drop target refuses `DragEnter`, `DragOver`, `Drop` and `DragLeave`
  with no effect. The text services' "called on another thread" case,
  `a_document_called_on_another_thread_is_refused`, does the same for the text store.
- `a_format_list_hands_each_format_out_once` for the enumerator's `Next`, `Skip`, `Reset` and
  `Clone`; that two threads never claim one format rests on `try_update` and has no test.
  `a_handler_callback_queues_its_reading` for the handler's channel, from the window's thread
  and from another.
- These tests are Windows-only and run in the nightly Windows job, not on a pull request
  (ADR-0375); a change to these files is run on Windows before it merges or names the run it
  still owes.

## Pros and cons of the options

### 1. A key in the object, the state in its thread's table

- Good, because the value is created, reached and dropped on one thread, proved by where it is
  stored and not by an assertion.
- Good, because `Rc`, `Cell` and `RefCell` state and the re-entrancy outcomes built on it stay
  as they are.
- Bad, because a wrong-thread call is found at run time, and a foreign release defers the
  destructor (§4).

### 2. `unsafe impl Send + Sync` with a thread check in each method

- Good, because a call costs one thread-id comparison and no lookup.
- Bad, because the last `Release` on another thread still drops the `Rc` state there: the
  destructor runs on the wrong thread, or the object has to leak or abort, which is what
  `send_wrapper` does and why ADR-0323 §3 bans it.
- Bad, because every method has to remember the check; a method added without it is undefined
  behaviour the compiler accepts.

### 3. `unsafe impl Send + Sync`, trusting the apartment

- Good, because the code does not change.
- Bad, because the claim is false for the case the bound exists for: COM marshals only an
  interface that was marshaled, and windows-rs's own documentation says `Agile = false` does not
  enforce affinity in the MTA.

### 4. Thread-safe state throughout

- Good, because every method answers every thread.
- Bad, because the provider and the text store are the application's and are not `Send`
  (ADR-0323 §4 removed those bounds), so the lock would guard a value that still may not cross.
- Bad, because TSF and OLE re-enter these objects from inside their own calls: a lock held
  across the call deadlocks where a `RefCell` reports the re-entry (ADR-0323 §5).

### 5. Post a foreign call to the owner and wait

- Good, because a foreign call is answered instead of refused.
- Bad, because it rebuilds the marshaling COM already does for a client that follows the rules,
  and deadlocks when the owner thread is waiting on the caller.
- Bad, because arguments (interface pointers, out-parameters) would cross threads unmarshaled.

### 6. Hand-written vtables

- Good, because nothing requires `Send + Sync` of a type the crate lays out itself.
- Bad, because it hides the defect: the state is still reachable from any thread, now behind
  an `unsafe` body for every vtable method and a hand-written reference count.

### 7. Agile objects with the free-threaded marshaler

- Good, because no apartment pays for marshaling.
- Bad, because it is the opposite promise: an agile object tells COM that every apartment may
  call it directly, which is true of none of the objects that hold owner state.

## More information

The bound and its reason are windows-rs's (`#[implement]`'s documentation in 0.101.0). The
dependency itself stays at 0.62 until `wgpu-hal`, `accesskit_windows` and `gpu-allocator` accept
the newer `windows` crate; this record does not depend on that move.
