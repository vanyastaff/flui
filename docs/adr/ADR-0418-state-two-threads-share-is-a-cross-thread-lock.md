# ADR-0418: State two threads share is a `CrossThreadMutex`

- **Status:** Implemented (2026-12-25)
- **Date:** 2026-12-08
- **Revised:** 2026-12-25: every crate has moved, so §3 and §4 state the finished rule, and clippy lists the
  calls that take a std guard beside the lock types (§4)
- **Supersedes:** [ADR-0408](ADR-0408-a-lock-is-parking-lots-which-does-not-poison.md) §1, §3
  and §4 and its Confirmation only (the choice of `parking_lot`'s types
  at each site: a FLUI crate locks through `flui_foundation::sync`, which wraps them; that no
  lock poisons stands; §4's move to
  `std::sync::nonpoison` now changes `flui_foundation::sync` alone), and
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  Confirmation's §5 bullet only (a `CrossThreadMutex`, not a raw lock under `#[expect]`)
- **Related:** [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 and §5 (the kinds of value that cross a thread, and no lock on owner-thread state),
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (a rule takes the first rung that states it),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2 (upstream types in a Stable
  crate's public API), [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §3 (no FLUI lock on the text path)
- **Sources:** `parking_lot` 0.12.5 (`Mutex`, `MutexGuard::map`, `ReentrantMutex`,
  `Condvar::wait_until`) and `lock_api` 0.4.14; rust-lang/rust#134645 (`std::sync::nonpoison`,
  unstable on 2026-12-08);
  clippy's `disallowed_types` (read from the nearest `clippy.toml` only); cargo-deny's `bans`
  with `wrappers`; Clang's Thread Safety Analysis (`GUARDED_BY`, which marks the state a lock
  guards so the compiler checks each access)

## Context and problem statement

ADR-0323 §5 says owner-thread state holds no lock: a lock stays only where two threads meet. Its
Confirmation named clippy's `disallowed-types` for the lock types in owner-local crates, with an
`#[expect]` where two threads meet. ADR-0408 then made `parking_lot`'s `Mutex`, `RwLock`,
`ReentrantMutex` and `Condvar` the one form of a lock, and rejected a newtype.

Those two rules cannot both be held by clippy. A raw `parking_lot::Mutex` reads the same in a
waker's ready queue as in a test recorder or a cache only the owner touches, and clippy reads one
`disallowed-types` list for the whole workspace, which holds every crate to the FxHash rule, and
listing the lock types there flags every lock in them, about 500 mentions. `flui-painting` keeps a
`clippy.toml` of its own for ADR-0416 §3, which must repeat the root's entries and had drifted
from them (an old `catch_unwind` reason, no std lock methods, no frame encoder methods).

How does a site say that a second thread reaches its state, so that a rule can refuse every lock
that does not?

## Decision drivers

- ADR-0323 §5 is held by a rung, not by a reviewer (ADR-0303): a lock the owner thread alone
  touches is refused by the build.
- A rung that holds from the first crate moved, not only once every crate has moved.
- No lock poisons (ADR-0408); the change to `std::sync::nonpoison` stays a one-file change.
- No cost over `parking_lot`: the same size, the same calls, inlined.
- No upstream type in a Stable crate's public API (ADR-0089 §2).

## Considered options

1. `flui_foundation::sync::{CrossThreadMutex, CrossThreadCondvar}` over `parking_lot`; a
   `deny.toml` ban on `parking_lot` whose `wrappers` shrink a crate at a time, then the root
   `disallowed-types` refuses std's lock types.
2. Each owner-local crate's own `clippy.toml` lists the lock types (the `flui-painting` form).
3. Keep ADR-0408: raw `parking_lot` everywhere, and §5 held by the readers of a review.
4. A lock annotated with the state it guards, checked for thread affinity (the `GUARDED_BY` form).
5. A type alias over `lock_api::Mutex<parking_lot::RawMutex, T>`.

## Decision

Chosen option: 1, because the type names the decision at each site, and the dependency ban
holds it for each crate as soon as that crate moves.

1. State two threads share is a `flui_foundation::sync::CrossThreadMutex<T: ?Sized + Send>`,
   waited on with a `CrossThreadCondvar`. Both are `#[repr(transparent)]` over
   `parking_lot::Mutex` and `parking_lot::Condvar`, with `#[inline]` methods: `new`, `lock`,
   `try_lock`, `get_mut` and `Default`; `CrossThreadMutexGuard::map` narrows a guard to a field
   (`MappedCrossThreadMutexGuard`); `wait` takes the guard and blocks until notified; `wait_for`, `wait_until` and `wait_while_until` take it and return
   `WaitEnd::{Woken, TimedOut}`, and `notify_all` says how many it woke. A holder whose own
   thread may lock again (code it calls under the guard calls back in) uses
   `CrossThreadReentrantMutex`, over `parking_lot::ReentrantMutex`, whose guard gives `&T` only. `T: Send`
   is the least a crossing needs, so `CrossThreadMutex<Rc<_>>` does not compile. `const`
   assertions in `sync.rs` state the sizes equal to `parking_lot`'s. A method no site calls yet
   (`into_inner`, `notify_one`) comes with its first
   caller.
2. A site uses it only for one of ADR-0323 §2's crossings: the cross-thread half of a waker (a
   `RebuildHandle`'s inbox), a host pool's queue, a handle's shared state, a callback the
   signature makes `Send + Sync` because another thread calls it. Owner-thread state stays `Rc`,
   `Cell`, `RefCell` (ADR-0323 §1).
3. `deny.toml` bans `parking_lot` with `flui-foundation` as the only FLUI crate among its
   `wrappers`; the others are third-party parents. A read-write shape gets its `CrossThread*`
   form with the first site that needs one.
4. The root `clippy.toml`'s `disallowed-types` lists std's `Mutex`, `RwLock` and `Condvar`, which
   `deny.toml` cannot ban, in test code too, and `disallowed-methods` lists the calls that take
   their guards, for a site that never writes the type or whose file carries a `disallowed_types`
   exception for its tables.
   `flui-painting`'s `clippy.toml` stays as ADR-0416 §3's rung: it is the root file with the
   text path's entry added (`CrossThreadMutex`), and a change to the root
   file is copied into it in the same change.
5. Names weighed: `CrossThreadMutex` uses the field's term for the shape (`Mutex`,
   `MutexGuard`) and leaves room for a `CrossThreadRwLock`; `CrossThreadLock` names the family,
   which the read-write sibling would share; `SeamLock` uses FLUI's word for a boundary between
   layers, which a lock between threads is not; `HandoffLock` names one use (passing a value
   over) and misnames a pool's queue.

### Consequences

- Good, because each lock site states that a second thread reaches it, which a reader and a
  search (`rg CrossThreadMutex`) can check against ADR-0323 §2.
- Good, because a moved crate is held by `cargo deny` at once, with no per-crate clippy file.
- Good, because the switch to `std::sync::nonpoison` touches `sync.rs` alone.
- Bad, because `flui-foundation` gains public types, and every crate's locks move, about 500
  mentions over the per-crate sweep.
- Bad, because the rule does not prove a crossing: a `CrossThreadMutex` an owner thread alone
  touches still compiles when `T: Send`. The type makes the claim visible; the readers check it.
- Bad, because `flui-painting`'s `clippy.toml` remains a copy that a reader keeps in step.
- Neutral, because `parking_lot` stays the implementation, linked by every application through
  `wgpu` already.

### Confirmation

- `crates/flui-foundation/tests/cross_thread_lock.rs`: a panic under the guard leaves the lock
  usable (`a_panic_under_the_guard_leaves_the_lock_usable`), `try_lock` refuses while held
  (`try_lock_answers_none_while_held`), a mapped guard keeps the lock held
  (`a_mapped_guard_keeps_the_lock_held`), a waiter parked on another thread is woken by
  `notify_all`, which counts it, or times out
  (`the_condvar_wakes_a_waiter_on_another_thread_and_times_out_otherwise`), and `{:?}` never
  blocks (`debug_prints_the_value_and_never_blocks`); the reentrant lock admits its holder
  again, keeps another thread out until the last guard drops and prints `<locked>` to it
  (`a_reentrant_lock_admits_its_holder_and_blocks_another_thread`).
- `flui-foundation`'s `tests/ui/cross_thread_mutex_needs_send.rs` and
  `cross_thread_reentrant_mutex_needs_send.rs` (an `Rc` refused, the diagnostic pinned by
  trybuild) and the `const` size assertions in `crates/flui-foundation/src/sync.rs`.
- `cargo deny check bans` (CI's `deps` job) refuses `parking_lot` in every other FLUI crate, and clippy's
  `disallowed_types` refuses std's locks in each target it builds.
- `docs/agents/rust.md` "Current forms" names `CrossThreadMutex` in its "Use" column and a raw lock in "Not".

## Pros and cons of the options

### 1. A `CrossThreadMutex`, a dependency ban, then one root list

- Good, because the decision is in the type at each site, and the ban holds each moved crate.
- Bad, because it adds public types and a workspace sweep.

### 2. A `clippy.toml` per crate

- Good, because no new type.
- Bad, because clippy reads only the nearest file, so each copy repeats every root entry and
  drifts, as `flui-painting`'s had.
- Bad, because a cross-thread site still needs an `#[expect]` saying so, which is the newtype's
  claim written as an exemption.

### 3. Raw `parking_lot` and readers

- Good, because nothing moves.
- Bad, because ADR-0323 §5 stays a rule no rung holds, and the 500 sites keep mixing both kinds.

### 4. A lock checked for thread affinity

- Good, because it would prove the crossing instead of claiming it.
- Bad, because Rust has no such analysis: `Mutex<T>` is `Sync` for any `T: Send`, so the type
  system cannot tell an owner-only `Arc<Mutex<_>>` from a shared one, and building the check is
  a compiler plugin or an xtask gate, the last rung ADR-0303 allows.

### 5. An alias over `lock_api`

- Good, because `lock_api`'s generic `Mutex` already carries every method, and no wrapper code
  is written.
- Bad, because an alias is the same type as `parking_lot::Mutex`, so neither clippy nor a
  reader can tell a sanctioned site from a raw one, and the upstream type stays in each
  signature (ADR-0089 §2).
