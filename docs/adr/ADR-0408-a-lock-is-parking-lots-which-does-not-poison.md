# ADR-0408: A lock is `parking_lot`'s, which does not poison

- **Status:** Accepted (2026-12-01)
- **Date:** 2026-12-01
- **Superseded-by:** [ADR-0418](ADR-0418-state-two-threads-share-is-a-cross-thread-lock.md) for §1,
  §3, §4 and the Confirmation's "Current forms" line only: a FLUI crate locks through
  `flui_foundation::sync::CrossThreadMutex`, which wraps `parking_lot`'s types, and the move to
  `std::sync::nonpoison` changes that wrapper alone.
- **Supersedes:** [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) §7 only (its
  `parking_lot` line: the contract locks with `parking_lot`, names none of its types in a public
  signature and no longer lists it in its `reach-forbid`; the contract still does not log), and
  [ADR-0092](ADR-0092-per-realm-text-over-parley.md) §10 step 6a only (its "`parking_lot` leaves
  flui-painting": the host face cache, off the text path, locks; with a `CrossThreadMutex` since
  ADR-0418)
- **Related:** [ADR-0258](ADR-0258-owner-turn-panic-boundary-and-terminal-exit.md) and
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a caught panic is
  contained and the next operation runs),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (state only the owner thread touches takes no lock at all),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2 (upstream types in a Stable
  crate's public API)
- **Sources:** Rust 1.62.0 release notes (std's `Mutex`, `Condvar` and `RwLock` on futexes on
  Linux); rust-lang/rust#134645 (`std::sync::nonpoison`, open and unstable on 2026-12-01); Armin Ronacher,
  "Abolish Lock Poisoning" (2026-11-25); `parking_lot` 0.12.5

## Context and problem statement

Where two threads share state, the workspace had three ways to lock it: `parking_lot::Mutex` (in
146 production files of 15 crates), `std::sync::Mutex` read through
`unwrap_or_else(PoisonError::into_inner)` (97 uses in 38 files of 12 crates), and `std::sync::Mutex` read
through `lock().expect(…)`, which turns a poisoned lock into a panic on every later call. Each new
file copied whichever form its neighbour used.

FLUI contains panics (ADR-0258, ADR-0287): a caught panic is reported and the next operation runs.
A poisoned std lock contradicts that. Read with `expect`, it fails every later call, so one
contained panic becomes a permanent failure somewhere unrelated. Read with `into_inner`, the
poison flag is ignored at every call site. Only one site used poisoning for anything:
`DisplayRegistry::mint` refused to run after a panic inside its own critical section, which runs
no user code and cannot unwind. Every application already links `parking_lot`, through `wgpu-core`
and `wgpu-hal`.

Which lock does FLUI's own code use for state that two threads share?

## Decision drivers

- A caught panic leaves the next operation working (ADR-0258); a lock must not turn a contained
  panic into a failure of every later call.
- One form per need ("Current forms"): a new file copies the right one, and a rule holds the
  choice, not a reviewer.
- No new dependency for an application, and none in a Stable crate's public API (ADR-0089 §2).
- The end state should be std's own lock once std has one that does not poison.

## Considered options

1. `parking_lot::{Mutex, MutexGuard, Condvar}` everywhere, held by a clippy rule.
2. `std::sync::Mutex` everywhere, read through one helper that ignores poison.
3. A newtype in `flui-foundation` over `std::sync::Mutex` that does not poison, switched to
   `std::sync::nonpoison` when that is stable.
4. Keep the three forms.

## Decision

Chosen option: 1, because it is the only option with no poisoning, no new dependency for an
application, and no new public type.

1. State that two threads share is locked with `parking_lot::Mutex` (`RwLock` where readers
   dominate, `ReentrantMutex` where one thread re-enters by design), waited on with
   `parking_lot::Condvar`. A guard is taken with `lock()`, which returns the guard: there is no
   poisoned state to recover, and a panic under the guard releases it while the stack unwinds.
2. State only the owner thread touches takes no lock (ADR-0323 §1). This decision does not change
   which state needs a lock.
3. A Stable crate locks with `parking_lot` internally and names none of its types in a public
   signature (ADR-0089 §2). The contract (`flui-platform`) drops `parking_lot` from its
   `reach-forbid`.
4. Once `std::sync::nonpoison` is stable, a new ADR moves this rule to std's lock. The guard API is
   the same (`lock()` returns the guard), so the change is mostly imports.

### Consequences

- Good, because a contained panic no longer fails every later call of a lock it held.
- Good, because the `expect` and `into_inner` call sites and their comments go away; a lock call is
  `lock()`.
- Good, because `parking_lot`'s `Mutex` is one byte and its `Condvar` waits on a guard it borrows,
  so a wait cannot hand back a different guard.
- Bad, because the contract crate reaches one more crate, which every application links already.
- Bad, because a critical section that does panic leaves its data as the panic left it. Such a
  section is a defect under the same rule as before: a critical section runs no user code
  ("Current forms", the first row).
- Neutral, because `DisplayRegistry::mint` no longer refuses after a panic inside its critical
  section. That section mints an id and inserts it into a map; nothing in it unwinds.

### Confirmation

- clippy's `disallowed-methods` lists `std::sync::Mutex::lock`, `try_lock`,
  `std::sync::RwLock::read`, `write`, `try_read`, `try_write` and `std::sync::Condvar::wait`, so
  the workspace gate (`cargo clippy --workspace --all-targets -- -D warnings`) refuses a std lock
  in production code.
  Test code is exempt from that lint at its crate root (ADR-0303 §5): no std lock is left there,
  and a reader of the review before a merge holds the rule in tests.
- AGENTS.md "Current forms" names `parking_lot` in its "Use" column and the std lock in "Not".

## Pros and cons of the options

### 1. `parking_lot` everywhere

- Good, because nothing poisons, and the most-used form in the workspace is the one kept.
- Good, because no application links anything new.
- Bad, because `flui-platform` and `flui-foundation` gain a dependency.

### 2. std everywhere with one helper

- Good, because no crate depends on `parking_lot` for its own locks.
- Bad, because the helper is a second way to call `lock()` that a new file can skip; the plain
  `lock()` still returns a `Result`.
- Bad, because 146 files that lock with `parking_lot` move for no behavioural gain.

### 3. A newtype in `flui-foundation`

- Good, because the eventual switch to `std::sync::nonpoison` touches one file.
- Bad, because it adds a public type to `flui-foundation`, and to `flui-sdk` for the packages that
  build on it alone, only to wrap what `parking_lot` already provides.
- Bad, because `RwLock`, `ReentrantMutex` and guard mapping would need wrappers too.

### 4. Keep the three forms

- Bad, because each form keeps being copied, and the `expect` form fails permanently after a
  contained panic.
