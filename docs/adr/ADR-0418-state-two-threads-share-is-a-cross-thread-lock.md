# ADR-0418: State two threads share is a `CrossThreadMutex`

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0408](ADR-0408-a-lock-is-parking-lots-which-does-not-poison.md) §1 and §3
  only (the choice of `parking_lot`'s types at each site: a FLUI crate locks through
  `flui_foundation::sync`, which wraps them; that no lock poisons, std's locks as disallowed
  methods and the move to `std::sync::nonpoison` stand), and
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  Confirmation's §5 bullet only (a `CrossThreadMutex`, not a raw lock under `#[expect]`)
- **Related:** [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 and §5 (the kinds of value that cross a thread, and no lock on owner-thread state),
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (a rule takes the first rung that states it),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2 (upstream types in a Stable
  crate's public API), [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §3 (no FLUI lock on the text path)
- **Sources:** `parking_lot` 0.12.5 (`Mutex`, `MutexGuard::map`, `Condvar::wait_until`);
  rust-lang/rust#134645 (`std::sync::nonpoison`, unstable on 2026-12-08); clippy's
  `disallowed_types` (read from the nearest `clippy.toml` only); Clang's Thread Safety Analysis
  (`GUARDED_BY`, which marks the state a lock guards so the compiler checks each access)

## Context and problem statement

ADR-0323 §5 says owner-thread state holds no lock: a lock stays only where two threads meet. Its
Confirmation names clippy's `disallowed-types` for the lock types in owner-local crates, with an
`#[expect]` where two threads meet. ADR-0408 then made `parking_lot`'s `Mutex`, `RwLock`,
`ReentrantMutex` and `Condvar` the one form of a lock, and rejected a newtype.

Those two rules cannot both be held by clippy. A raw `parking_lot::Mutex` reads the same in a
waker's ready queue as in a test recorder or a cache only the owner touches, and clippy reads one
`disallowed-types` list for the whole workspace: thirteen crates already opt into it for the
FxHash rule ([gaps](../gaps.md#most-crates-still-hash-ids-with-siphash)), and listing the lock
types there flags every lock in them, about 500 production mentions. `flui-painting` works around
this with a `clippy.toml` of its own, which must repeat the root's entries and has already
drifted from them (its `catch_unwind` reason is the old one, and it lacks ADR-0408's std lock
methods and the frame encoder's methods).

How does a site say that a second thread reaches its state, so that a rule can refuse every lock
that does not?

## Decision drivers

- ADR-0323 §5 is held by a rung, not by a reviewer (ADR-0303): a lock the owner thread alone
  touches is refused by the build.
- One list for the workspace: no crate repeats the root's clippy configuration.
- No lock poisons (ADR-0408); the change to `std::sync::nonpoison` stays a one-file change.
- No cost over `parking_lot`: the same size, the same calls, inlined.
- No upstream type in a Stable crate's public API (ADR-0089 §2).

## Considered options

1. `flui_foundation::sync::{CrossThreadMutex, CrossThreadCondvar}` over `parking_lot`, and the root
   `disallowed-types` refuses the raw lock types.
2. Each owner-local crate's own `clippy.toml` lists the lock types (the `flui-painting` form).
3. Keep ADR-0408: raw `parking_lot` everywhere, and §5 held by the readers of a review.
4. A lock annotated with the state it guards, checked for thread affinity (the `GUARDED_BY` form).

## Decision

Chosen option: 1, because it is the only one that a single workspace list can hold, and the type
names the decision at each site.

1. State two threads share is a `flui_foundation::sync::CrossThreadMutex<T>`, waited on with a
   `CrossThreadCondvar`. Both are `#[repr(transparent)]` over `parking_lot::Mutex` and
   `parking_lot::Condvar`, with `#[inline]` methods: `new`, `lock`, `try_lock`, `get_mut`,
   `into_inner`; `CrossThreadMutexGuard::map` narrows a guard to a field
   (`MappedCrossThreadMutexGuard`); `wait`, `wait_until` and `wait_for` take the guard, and a timed wait
   returns `WaitEnd::{Woken, TimedOut}`. `const` assertions in `sync.rs` hold the sizes equal to
   `parking_lot`'s.
2. A site uses it only for one of ADR-0323 §2's crossings: the cross-thread half of a waker, a
   host pool's queue, a handle's shared state. Owner-thread state stays `Rc`, `Cell`, `RefCell`
   (ADR-0323 §1).
3. The root `clippy.toml`'s `disallowed-types` lists `parking_lot::Mutex`, `RwLock`,
   `ReentrantMutex`, `Condvar` and std's `Mutex`, `RwLock`, `Condvar`. Each crate takes the rule
   when it opts into `clippy::disallowed_types` with its FxHash sweep, so a crate that opts in
   holds no raw lock. A read-write or re-entrant shape gets its `CrossThread*` type with the first
   crate that needs it, in the change that moves that crate.
4. The entries land in the change that moves the last crate opted into `disallowed_types` off raw
   locks; `flui-painting`'s `clippy.toml` is deleted in that change, and ADR-0416 §3's rule (no
   FLUI lock on the text path) is then held by its readers until a rung states it.
5. Names weighed: `CrossThreadMutex` says what the value is, a lock a second thread reaches;
   `SeamLock` uses FLUI's word for a boundary between layers, which a lock between threads is
   not; `HandoffLock` names one use (passing a value over) and misnames a pool's queue.

### Consequences

- Good, because each lock site states that a second thread reaches it, which a reader and a
  search (`rg CrossThreadMutex`) can check against ADR-0323 §2.
- Good, because one root list holds both the FxHash and the lock rules, and the copied
  `clippy.toml` goes.
- Good, because the switch to `std::sync::nonpoison` touches `sync.rs` alone.
- Bad, because `flui-foundation` gains public types, and every crate's locks move, about 500
  mentions over the per-crate sweep.
- Bad, because the rule does not prove a crossing: a `CrossThreadMutex` an owner thread alone
  touches still compiles. The type makes the claim visible; the readers check it.
- Neutral, because `parking_lot` stays the implementation, linked by every application through
  `wgpu` already.

### Confirmation

- `crates/flui-foundation/tests/cross_thread_lock.rs`: a panic under the guard leaves the lock
  usable (`a_panic_under_the_guard_leaves_the_lock_usable`), `try_lock` refuses while held, a
  mapped guard keeps the lock held, and a waiter on another thread wakes or times out.
- The `const` size assertions in `crates/flui-foundation/src/sync.rs`.
- Once item 4 lands, the workspace gate (`cargo clippy --workspace --all-targets -- -D warnings`)
  refuses a raw lock in every crate that opts into `disallowed_types`. Until then
  [gaps](../gaps.md#crates-still-lock-with-raw-parking_lot-types) lists the crates still on raw
  locks.
- AGENTS.md "Current forms" names `CrossThreadMutex` in its "Use" column and a raw lock in "Not".

## Pros and cons of the options

### 1. A `CrossThreadMutex` and one root list

- Good, because the decision is in the type at each site, and one list refuses the rest.
- Bad, because it adds public types and a workspace sweep.

### 2. A `clippy.toml` per crate

- Good, because no new type.
- Bad, because clippy reads only the nearest file, so each copy repeats every root entry and
  drifts, as `flui-painting`'s has.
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
