# Rust in the crates

For production code under `crates/` and `src/`. The two headings are the lists
[`AGENTS.md`](../../AGENTS.md) describes; tests, views, rendering and hosts have files of their own
beside this one.

## Current forms

| Need | Use | Not |
|------|-----|-----|
| An owner changes its state, then runs code it does not own | `flui_foundation::panic::commit` or `commit_into`, and `Outbox` (ADR-0287) | the listener, waker or `Drop` run while the borrow or guard is held |
| Keep the first of several caught panics and resume it after cleanup | `FirstPanic`; a payload nobody resumes goes to `discard_payload` (ADR-0281); `PanicRecovery` only where a seam lends its `RecoveryScope`: a notifier, `commit_into` (ADR-0287 §3) | a crate-local fold, `PanicRecovery` as one, a payload kept or `mem::forget`ten |
| Go on with a caught panic, or hand it to another thread | `FirstPanic::resume`, `CaughtPanic::raise`, and a `CaughtPanic` in what carries it there, so the next catch keeps where it was raised (ADR-0537) | `into_payload()` then `resume_unwind`, a bare `Box<dyn Any + Send>` between a catch and its report ([gaps](../gaps.md#panic-holders-that-hand-a-payload-on-without-its-location)) |
| State only the owner thread touches | `Rc` with `Cell` or `RefCell`; a re-entry that finds it busy gets a typed outcome (ADR-0323 §1) | `Arc<Mutex<_>>`, atomics, `try_lock` as a re-entrancy detector, `Send + Sync` on a callback that never leaves the thread |
| State two threads share, for a crossing ADR-0323 §2 names | `flui_foundation::sync::CrossThreadMutex`, `CrossThreadCondvar`, or `CrossThreadReentrantMutex` where the holder may lock again (ADR-0418); the atomics of `flui_foundation::sync::atomic`, `sync::thread::start` and `sync::crossing` where `Schedules` explores the protocol | a raw `parking_lot` or std lock, a lock around state one thread touches |
| Wait for what another thread or program does | a channel, `CrossThreadCondvar::wait_for`, or `std::thread::park_timeout` with an `unpark` for a thread that works at an interval; where nothing tells of it, a sleep under `#[expect(clippy::disallowed_methods, reason = "ADR-0634: …")]` whose reason says why | a loop over a sleep and a flag the same process sets |
| A list of listeners | `Notifier<Arg>` or `ChangeNotifier`, whose `listen` and `subscribe` return a `Subscription`; `flui_foundation::Hosted` for a value shared through one `Rc` that tells its readers; `flui_painting::PaintSource` for a record read at paint (ADR-0423 §1) | a `Vec` of callbacks behind a `notifying: bool` |
| A hash table keyed by ids or fingerprints the process mints | `rustc_hash::FxHashMap` or `FxHashSet`; a per-frame set over tree ids is `flui_foundation::SlotSet` or `SlotIndex` | `FxHash*` for keys an application or its content supplies (view keys, authored sizes, font names, paths): those keep std with `#[expect(clippy::disallowed_types, reason = "…")]` |
| Sort a list that is short, as most are, or sorted seldom | `flui_foundation::ShortSort`: `sort_short`, `sort_short_by`, `sort_short_by_key`, compiled once for all types | the sorts of `std`, 6 to 20 KB of a release build for each type and comparison; they stay for a list that may be long and in no order (a scene, a path, a tree), and in tests |
| A new identity | `flui_foundation::sequence::IdMint`, `AtomicIdMint` where two threads mint from one domain, a generational key over `GenSlots` (ADR-0313), or, for a domain whose ids must resolve in one arena alone, a sealed key over `SealedGenSlots` (ADR-0565) | `wrapping_add`, a `pub` integer field, an ID taken from an OS handle or a pointer, `GenSlots` with an owner check beside the id |
| Read or write a local pipe or socket without blocking | `flui_protocol::endpoint::PolledStream` | a write probe, chunking or `Ok(0)` mapping of your own; `set_recv_timeout` on a Windows pipe, which has none |

**ID offset.** `ViewId`, `LayerId` and `SemanticsId` hold `slab_index + 1`. `UiRuntimeId` and
`DataTransferId` are plain generational keys: minted with `new_gen(slab_index, generation)`, read
with `.index()`. `RenderId` (ADR-0565) and `ElementId` (ADR-0636) are sealed: each owner's
`SealedGenSlots` mints them, a test builds `fixture(slot, count)`, and outside their owner they
are named by `name()`, a `SlotName`.

## Rules a reader holds

- **Tiers.** A dependency points down the tiers its manifest's `[package.metadata.flui]` states and
  keeps to the `reach-forbid` and `allowed-dependents` beside them; an exception names the ADR that
  removes it (ADR-0081, [crates](../crates.md)). A crate's top-level modules import in one
  direction (ADR-0081 §5).
- **The language is the pinned toolchain's** (`rust-toolchain.toml`): what it made stable is read in
  its release notes, not recalled.
- **No process-global state.** A `static` or `thread_local!` outside tests is immutable data, a
  private ID counter, or granted by ADR-0097, for `OWNER_VALUES` by ADR-0419 §3, for the count of the
  global allocator (`flui_foundation::heap`) by ADR-0403 §6, for the seal table of a sealed id domain by
  ADR-0565 §3, for the mark of a kind of payload (`flui_foundation::reached`) by ADR-0594 §1, or for the
  canvas a browser draws glyphs in (`flui_native::fonts`) by ADR-0644 §2. State
  belongs to a UI runtime.
- **Threads.** No new `unsafe impl Send` or `Sync` (ADR-0323 §3). A `Send` or `Sync` in the facade's
  API sits at one of the seven kinds of value ADR-0323 §2 lets cross.
- **Public API.** A Stable crate names an upstream type only as ADR-0089 §2 allows. No snapshot
  lists the facade's surface, so a change to it is read in the diff. A new `pub` item has a
  production caller, or the pull request names the follow-up that brings one.
- **Names.** A constructor that can fail is `try_new`. A context is bound as `ctx`. A description
  type's builder method has the bare name, without `with_` (ADR-0325; what keeps `with_` is in
  [extending](../extending.md#a-widgets-constructor-and-names)).
- **A method's name says whether it asks or acts.** `is_`, `has_`, `can_` and `was_` only answer. What
  changes state is a command (`seek_to`, `mark_untold`), a value taken over is `set_…`, and a fact
  another party reports is `on_…` (`on_late_frame`), not a story about the receiver (`goes_to`,
  `is_told`). A method an Objective-C protocol calls takes its selector's name
  (`did_commit_navigation`).
- **A type's name is a noun** that reads without its module's path: `FrameRequestOutcome`, not a
  participle alone (`Settled`, `Placed`). A wrapper over any `T` may keep one (`Pooled<T>`).
  Nor does a vague noun repair one: `Facts`, `Findings`, `Look`, `Sighting` and a metaphor (`Debt`,
  `Loan`) say no more than the participle did. The word is the one the field uses: `Metadata`,
  `State`, `Summary`, `Pending…`, `Cached…`.
- **A field is named for its type.** What holds a `PendingClear` is `pending_clear`, a list of them
  `pending_clears`, and so are the parameter, the local and the method that returns it. Inside a
  struct of the same word the word goes: `Abandons::pending`, not `Abandons::pending_abandons`. A
  rename of a type takes these, the comments and the quoted `Red-check:` lines with it.
- **Panics.** A production `expect` or `panic!` says `BUG: <invariant>` or names its `try_` twin, and a
  debug check of a caller's contract says what the caller did; libraries return `thiserror` types,
  applications use `anyhow` ([policy](../PANIC-POLICY.md)).
- **Types over reading.** Values that are easy to confuse are newtypes, not `type` aliases. A
  generic-return call (`.into()`, `.parse()`, `collect()`) names its target type where the reader
  would have to infer it. A `SAFETY:` comment names the invariant, not the operation.
- **Lint exceptions** are `#[expect(lint, reason = "…")]`; `#[allow]` only where the lint fires under
  some configurations.
