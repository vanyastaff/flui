# ADR-0313: A generational slot never mints an id twice

- **Status:** Accepted (2026-11-04)
- **Date:** 2026-11-04
- **Revised:** 2027-01-01: `GenSlots::seed_generation` is gated behind `cfg(any(test, feature = "testing"))`
- **Superseded-by:** [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) for §1's range of a generation (`u32` up to `u32::MAX`) and its "minted only by the ledger" entry; §1's checked step remains in force
- **Superseded-by:** [ADR-0565](ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)
  for §2's `GenSlots` as the one ledger and a slot's first and last value, for the row of the
  render tree's slab in §3, and for §1's `Generation` as the upper half of a sealed key: a sealed
  arena keeps a `SealedGenSlots` that mints from its lease's floor and closes a slot at
  `Count::LAST`, and a resolve compares seal and count. `GenSlots` with its `Release`, the peek
  and the commit, and the other rows of §3, remain in force
- **Superseded-by:** [ADR-0636](ADR-0636-an-element-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)
  for §2 and §3 for the element tree row only: `ElementTree` keeps a `SealedGenSlots` and retires
  an exhausted slot instead of refusing its removal with a panic
- **Related:** [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) §4 (the counter ids'
  issuance stays `flui_foundation`, the `IdMint` family); [ADR-0209](ADR-0209-nested-scroll-connection.md)
  (the input sequence's id and the mint contract it rests on);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a caught panic's owner
  turn may not re-mint a released identity); [ADR-0098](ADR-0098-owned-f64-geometry-values.md)
  (checked values, the rule the packed keys inherit); the **ID offset** rule of
  [rust.md](../agents/rust.md), which this record's first section states as a type
- **Revised:** 2027-01-01: the tests are named by the module that holds them.
- **Sources:** the workspace on main `1bac2457b` (2026-11-03), whose per-arena bookkeeping this
  record's table lists with its evidence

## Context and problem statement

A generational id packs a slot's index with a non-zero generation, so a stale id fails its
compare instead of addressing the slot's next occupant (ABA). Every tree hand-rolls this
bookkeeping today, and each picked its own exhaustion policy:

| Arena | Generation form | Exhaustion policy | Evidence (main `1bac2457b`) |
|---|---|---|---|
| The reactive signal graph | a bare `u32` per node | the claim's step checked, then a release whose live generation is `u32::MAX` leaves the free list un-restocked | `crates/flui-view/src/reactive/mod.rs:374-400`, `:561-577` |
| The element tree | a raw `NonZeroU32` per slab index | a preflight before teardown, a commit after; exhaustion panics and refuses the removal with the occupant kept | `crates/flui-view/src/tree/element_tree.rs:658-668`, `:1949-1967` |
| The render tree's slab | a raw `NonZeroU32` slot field with a `RETIRED` sentinel | `vacate` steps, or retires the slot into the slab's own free list | `crates/flui-rendering/src/storage/node_slab.rs:198-229` |

Three shapes, three exhaustion outcomes (a free-list omission, a panic, a retirement mark), and
no type: the rule reaches a reviewer only as prose, and the next arena copies whichever shape it
reads first. The identity theme calls this out (`x-invariants-07`: identity "compare by label,
stale generations, counters that wrap" is the recurring defect each copy re-risks). Where does
the one policy live?

## Decision drivers

- "Rules are types": the compiler before a lint, a lint before review (`AGENTS.md`, "Design
  stance"). An ADR that states the policy in words only leaves every next arena to re-decide it.
- No id is ever minted twice for one slot, on any target: a wrapped or seeded-again generation is
  the ABA defect the packing exists to prevent.
- A caught panic between a release's bookkeeping steps must not be able to mint the released
  identity again (ADR-0287's owner turn resumes code that holds foreign handles).
- The frame path is synchronous: the ledger is plain owner-thread state; nothing here crosses a
  thread and nothing here takes a lock.

## Considered options

1. One typed generation value and one ledger in `flui-foundation`, adopted by the trees.
2. Words only: this record states the policy; every arena keeps its hand-rolled bookkeeping.
3. A storage-owning arena: the ledger carries the arena's `Vec` or slab of nodes and its free
   list, and the trees adopt wholesale.

## Decision — Chosen option 1, because …

The trees' storage is not what repeats; their generation bookkeeping is. Option 2 keeps the
review-time rule the drivers start from, and option 3 rebuilds two storage types that the frame
path and layout touch everywhere, to carry bookkeeping the ledger can carry without owning the
storage.

### §1. A generation is a checked, 1-based, non-zero `u32`

`flui_foundation::generation::Generation` is the type, minted only by the ledger of
the next section:

```rust
pub struct Generation(NonZeroU32);
impl Generation {
    pub const FIRST: Self;                          // a fresh slot's first
    pub const fn as_u32(self) -> u32;               // the packed value
    pub const fn as_nonzero(self) -> NonZeroU32;    // the packed-key ctor's form
    pub const fn is_last(self) -> bool;
    pub const fn next(self) -> Option<Generation>;  // the checked step; None closes a slot
}
```

- `next()` refuses past the last: no generation wraps, so an id an arena minted cannot be minted
  again (the audit's identity rule, as a type).
- The bare-`u32` and raw-`NonZeroU32` fields the trees keep today are the replaced forms; they
  stay nowhere once §3's adoptions land.

### §2. The ledger: `GenSlots`, one bookkeeping, one close

`flui_foundation::generation::GenSlots` carries the live generation of every slot, parallel to
the arena's storage, and nothing else — the storage and the free list stay with the arena:

```rust
pub struct GenSlots { /* the live generation per slot */ }
impl GenSlots {
    pub fn mint_fresh(&mut self) -> Generation;               // the arena grew by one slot
    pub fn mint_recycled(&mut self, slot: u32) -> Generation; // the slot returns: one checked step
    pub fn generation(&self, slot: u32) -> Option<Generation>;
    pub fn peek(&self, slot: u32) -> Option<Release>;
    pub fn commit(&mut self, release: Release);
}
```

- The release's step is *carried*: `peek` mints a `Release` (the slot, the carry it saw, the
  next generation) *before* the release runs user code — an element's unmount hooks — and
  `commit` applies it afterward. A caught panic between the two steps nothing, so the released
  identity cannot be minted from under a partially torn-down occupant, and a release cannot
  commit a step it never peeked (the type, not the convention, carries it).
- An exhausted slot is *closed at its release*: `peek` answers `None`, the arena re-lists
  nothing, and the ledger keeps the final generation so every stale handle keeps refusing the
  compare forever. An arena whose storage owns circulation (the element tree's slab) *refuses
  the release* — before any mutation, the occupant stays — because a slab that will re-serve a
  freed index cannot exclude one the ledger closed.

### §3. The adoption map

Which ledger call each tree uses, and at which point:

| Tree | Step | Close |
|---|---|---|
| The reactive signal graph | `mint_recycled` at the free-list claim (the claim's advance, as today) | at release: `peek` is `None`, so the release re-lists nothing |
| The element tree | `peek` before teardown, `commit` after the removal's own mutation | `peek`'s `None` refuses the removal before any hook, and the occupant stays |
| The render tree's slab | `mint_fresh` for a new slot; `peek` before a slot is emptied, `commit` after; a resolve, the lease's included, compares the id with the generation of the occupant, which the slot's header holds from insert to removal | at release: `peek` is `None`, the slot is retired and stays off its free list |

`Generation::FIRST` (one) replaces the fresh-slot bases: the signal graph's fresh slots carry
generation 0 today and carry one from this record's date, and every compare against a live id
checks the ledger.

### Consequences

- Good, because the exhaustion policy is a type a reviewer reads once, and every later arena
  mints through the ledger instead of copying a shape.
- Good, because the release's preflight/commit pair is the type that pins "check before
  destruction" — the caught panic between the two steps nothing.
- Bad, because the packed generation's base shifts for the signal graph's slots; a trace field
  that recorded a generation before this record does not match one recorded after (release notes
  carry the break, not a migration).
- Bad, because the ledger is one more indirection between the arena's storage and its resolve;
  the compare stays one lookup, and the ledger's `Vec` is as flat as the fields it replaces.
- Neutral, because exhausting a generation needs 2³² recycles of one slot: the close is a policy
  the code keeps, not a case a run reaches.

### Confirmation

- The compiler: no `GenSlots` or `Generation` constructor takes a raw generation in a non-testing
  build (`seed_generation` is gated behind `cfg(any(test, feature = "testing"))`);
  `Generation::next` is `const` and checked, so no arena can compile a wrapping step.
- The tests: `crates/flui-foundation/tests/generation.rs` (`a_fresh_slot_starts_at_its_first_generation`,
  `a_recycled_slot_steps_to_the_generation_it_mints_next`,
  `an_exhausted_slot_has_no_release_step_and_closes_forever`,
  `a_release_commit_applies_only_what_its_peek_minted`,
  `slots_the_bookkeeping_does_not_carry_yet_grow_in_as_fresh_firsts`); the signal graph's
  `reactive::tests`: `a_signal_slot_at_its_last_generation_is_retired_not_reused`
  and `unmounting_an_element_releases_what_it_owned_and_its_reads`
  (`crates/flui-view/src/reactive/mod.rs`); the element tree's
  `exhaustion_refusal_matrix` (`crates/flui-view/src/tree/element_tree/tests/exhaustion_refusal_tests.rs`):
  an exhausted removal refuses twice with the occupant live, per removal mode and per subtree
  position, through the public tree, and the parent tree's
  `element_tree::tests`, `stale_id_after_slot_reuse_resolves_none` still names the
  release's compare.

An accepted record whose every section is built becomes `Implemented` — the gaps entry below is
what holds this record at `Accepted`.

## Pros and cons of the options

### 1. The typed generation and the adopted ledger

- Good, because the policy is a type: the checked step and the carried release compile, and
  review stops re-deciding exhaustion.
- Good, because the trees keep their storage: the frame path's accessors are unchanged calls to
  a flatter `Vec`.
- Bad, because the ledger is cross-crate state the resolve must consult; a debug-only
  peek/commit compare is the only runtime check.

### 2. Words only

- Good, because no public API moves and no tree's internals change.
- Bad, because the three policies stay: the next arena re-derives one of them, which is the
  defect the audit's identity theme names.

### 3. The storage-owning arena

- Good, because one arena type carries storage, circulation and generations together.
- Bad, because both trees' storage is load-bearing in layout, paint and reconciliation;
  replacing it to carry bookkeeping the ledger holds without the storage spends the change on
  the part that has not been wrong.

## More information

- The state this record replaces is the three shapes in the context table, on main
  `1bac2457b`, each its own generation ledger; the render slab's shape
  (`crates/flui-rendering/src/storage/node_slab.rs`) is the one this record's ledger mirrors, and
  the slab keeps its generations in the ledger (§3).
- The audit's identity theme (`x-invariants-07`, theme T11, `D:\flui`-reporting set of
  2026-11-03) called for `Generation` with a checked `next` and a `GenSlots` whose exhausted slot
  leaves circulation; this record is that step's record, with the peek/commit split and the two
  close shapes the trees already kept.