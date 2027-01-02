# ADR-0636: An element id carries its owner's seal above its count and resolves in no other owner

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Supersedes:** [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) §2 and §3 only for the row of the element tree (it holds a `SealedGenSlots` and retires an exhausted slot instead of refusing its removal with a panic); [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) §1 only for `ElementId` (sealed key layout and removal of `ElementId`'s `Deserialize`)
- **Related:** [ADR-0565](ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md) (the sealed key layout, `SealPool`, `SealedGenSlots` and `SlotName` established for `RenderId`), [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (the generational slot contract), [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) (reserved domain bit), [ADR-0097](ADR-0097-no-process-global-state-gate.md) (permanent seal-table grant)

## Context and problem statement

`ElementId` is a plain generational key (`(generation << 32) | slot` in a `NonZeroU64`), and `ElementTree` tracks slot generations with `GenSlots` starting at slot 0 and `Generation::FIRST`. Two `ElementTree` instances in the same process (two windows or two UI runtimes) mint identical `ElementId` values for unrelated nodes. `ElementTree::resolve_index` checks only the slot index and generation, so an `ElementId` from one tree resolves to a live node in another tree.

Separately, `ElementTree` stores nodes in `PagedSlab<ElementNode>`, which owns slot circulation. When a slot reaches its last generation, `ElementTree::next_generation` refuses removal with a `panic!`. Under a sealed key (25-bit `Count`, 33 554 431 counts on a fresh seal and 4 194 304 on the latest lease), panicking on removal at `Count::LAST` would crash a long-lived window rather than retiring the exhausted slot.

How does `ElementTree` reject every foreign `ElementId` in O(1) without widening `ElementId` past 64 bits and without panicking when a slot exhausts its counts?

## Decision drivers

- `ElementId` stays 64 bits (`NonZeroU64` niche preserved, `size_of::<Option<ElementId>>() == 8`).
- `resolve_index` remains one integer comparison with no extra allocation or hash lookup.
- Exact cross-owner rejection across all live and recycled `ElementTree` instances in one process, matching `RenderId` (ADR-0565).
- Slot exhaustion is handled by retiring the slot (never returning it to the free list), never by panicking during unmount.
- External inspector links (`Link::Element`) and diagnostics do not expose the process-local seal; they carry `SlotName` (slot and count), matching `Link::Render`.

## Considered options

1. **Seal `ElementId` as `GenId<markers::Element>` with `Key = SealedKey` and retire exhausted slots in `ElementTree`.** Reuse the ADR-0565 `SealedKey` (`12-bit ArenaSeal | 25-bit Count | 26-bit slot`), `SealPool`, `SealedGenSlots`, and `SlotName` machinery.
2. **Keep `ElementId` unsealed and add an owner tag beside `ElementId` in `BuildOwner` APIs.** Doubles handle size or requires every caller to pass a separate owner token.
3. **Keep `ElementTree::next_generation` panicking on `Count::LAST`.** Unacceptable under the 25-bit count space of a sealed key.

## Decision

Chosen option: 1, because it reuses the verified ADR-0565 sealed-key mechanism with zero per-id memory growth and closes both cross-tree aliasing and exhaustion panics in one step.

1. **`ElementId` is `GenId<markers::Element>` with `Key = SealedKey`.** `markers::Element` implements `SealedDomain` backed by `static ELEMENT_SEALS: SealPool<markers::Element>` (under the ADR-0097 §2 grant for sealed id domains). `ElementId` drops its separate manual struct, `new_gen`, `as_u64`, `generation`, and `serde` impls; external consumers that need a seal-free name use `ElementId::name() -> SlotName`, and tests use `ElementId::fixture(slot, count)` or `ElementId::new(n)` (fixture at seal 0).
2. **`ElementTree` owns its slot circulation and `SealedGenSlots<markers::Element>`.** `ElementTree` stores nodes in a `PagedVec` of slots (`Vacant`, `Occupied`, `Retired`) with an explicit free list and a `SealedGenSlots<markers::Element>` ledger. `ElementTree::try_new` leases a seal (and `ElementTree::new` panics on `SealRefused` for ergonomic construction where 4 095 live trees are not exceeded). `resolve_index` checks `u64::from(slot.occupant) == self.ledger.count_of(id)`.
3. **Exhausted slots retire.** When a slot at `Count::LAST` is removed, its slot transitions to `Retired` and is never pushed onto the free list. Removal succeeds without panicking, and the retired slot never mints another id.
4. **Inspector links name elements by `SlotName`.** `inspect::Link::Element` carries `SlotName` (as `Link::Render` does), and `ElementTree::named(SlotName) -> Option<ElementId>` resolves it back to the tree's live sealed id.

### Consequences

- Good, because an `ElementId` from another `ElementTree` or a fixture id resolves nowhere in `ElementTree` and `BuildOwner` at the same O(1) cost as before.
- Good, because `ElementId` and `RenderId` share one sealed-key implementation (`GenId<T>` with `SealedKey`), removing ~200 lines of duplicate code in `flui-foundation/src/id.rs`.
- Good, because a slot reaching `Count::LAST` retires cleanly instead of panicking on unmount.
- Bad, because a single process can hold at most 4 095 live `ElementTree` instances simultaneously (same bound as `RenderTree` in ADR-0565).
- Neutral, because `ElementId` has no `serde` impl; wire protocols already use `flui_protocol::ElementId`.

### Confirmation

- Compile-time size and niche assertions in `crates/flui-foundation/src/id.rs` (`size_of::<ElementId>() == 8`, `size_of::<Option<ElementId>>() == 8`).
- `an_element_id_of_another_tree_resolves_nowhere` in `flui-view` testing cross-tree rejection across `ElementTree` and `BuildOwner` by-id methods.
- Slot exhaustion test in `flui-view` verifying that removing a slot at `Count::LAST` succeeds, retires the slot, and never reuses it.

## Pros and cons of the options

### 1. Sealed `ElementId` on `SealedGenSlots` with slot retirement

- Good, because zero extra bytes per id, single integer compare on resolve, unified with `RenderId`.
- Bad, because 26-bit slot cap (67M live slots per tree) and 4 095 concurrent live trees per process.

### 2. Separate owner tag beside `ElementId`

- Good, because preserves 31-bit generation width.
- Bad, because widens every stored `ElementId` in child lists, dirty queues, and reactive edges.

### 3. Keep panicking on `Count::LAST`

- Good, because keeps `PagedSlab` unchanged.
- Bad, because crashes long-lived presentations under 25-bit sealed counts.

## More information

- Closes `docs/gaps.md#an-element-id-resolves-in-another-element-tree`.
- Mirrors [ADR-0565](ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md).
