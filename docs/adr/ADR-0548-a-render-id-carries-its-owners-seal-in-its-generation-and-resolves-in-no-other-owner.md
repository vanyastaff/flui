# ADR-0548: A render id carries its owner's seal in its generation and resolves in no other owner

- **Status:** Proposed (2026-12-27)
- **Date:** 2026-12-27
- **Related:** [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (the `GenSlots`
  ledger; its §2 base and close and the render row of §3 are restated here for a sealed arena),
  [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) (a
  generation is 31 bits; §1's word is split here for a sealed arena),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (process-global state; §3 here asks for one
  static per sealed domain), [ADR-0190](ADR-0190-owner-local-render-invalidation.md) (the two
  by-id mints of an invalidation capability),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (a `RenderId` is a plain value that crosses threads)
- **Sources:** the workspace on main `ef77dfebb` (2026-12-27); `salsa-rs/salsa@f7cb8dcb` (0.29.0),
  `zed-industries/gpui@ae352876`, `bevyengine/bevy@a0577b5c` (0.20.1), `linebender/xilem@ca9a62e3`,
  `orlp/slotmap@2d56154b` (1.1.1), `criterion-rs/criterion.rs@7f0d7455` (0.8.2),
  `uazu/qcell@a37533f6` (0.5.5), cited inline

## Context and problem statement

A `RenderId` is `(generation << 32) | slot` in a `NonZeroU64`
(`crates/flui-foundation/src/id.rs:714-724`). Every render tree mints from slot 0 and
`Generation::FIRST` (`crates/flui-foundation/src/generation.rs:152-156`), so two `PipelineOwner`s
of one process hold equal ids for different nodes. A resolve is one load and one compare of the
generation, `occupied && generations.generation(id.index()) == Some(id.generation())`
(`crates/flui-rendering/src/storage/node_slab.rs:92-94`), and it accepts the other owner's id.

| Fact | Evidence at `ef77dfebb` |
|---|---|
| Four doc comments promise that a foreign id is refused | `crates/flui-rendering/src/pipeline/owner/invalidation.rs:43`, `:60`; `owner/query.rs:42`, `:142` |
| `render_invalidation_handle` checks the slot and its attachment epoch only, and every node's epoch starts at `AttachmentEpoch::FIRST` | `owner/invalidation.rs:46-56`; `crates/flui-rendering/src/storage/entry.rs:64` |
| 52 public methods of `PipelineOwner` take a `RenderId`; the slab has one resolve, which `get`, `get_mut`, `remove`, the header reads and the layout lease share | `rg` over `pipeline/owner.rs` and `pipeline/owner/`; `storage/node_slab.rs:92-94`, `:151-183`, `:358-370` |
| The by-id mint of the cross-thread handle has no caller outside tests; the owner-local mint has two | `crates/flui-view/src/element/sliver_adaptor.rs:746`, `crates/flui-runtime/src/renderer_binding.rs:56` |
| Files of 13 crates, one package and the facade name `RenderId`; a node holds two child ids inline in 24 bytes | `rg`; `crates/flui-rendering/src/storage/links.rs:14-17` |
| A `RenderNode` is bounded at 208 bytes | `render_node_slot_stays_within_its_budget`, `crates/flui-rendering/tests/layout_record.rs:13-20` |
| A render object's accessibility id, AccessKit `NodeId`, agent handle and inspector link are the same packed number, and the two texts spell the generation after a dot (`e12.3`, `r12.3`) | `crates/flui-semantics/src/identity.rs:48-56`, `crates/flui-semantics/src/agent.rs:849-857`, `crates/flui-protocol/src/tree/handle.rs:35-47`, `crates/flui-foundation/src/inspect/tree.rs:64-68`, `inspect/link_text.rs:63-66` |
| Relocation tokens and layout premises carry an allocation-identity seal the owner compares with `Rc::ptr_eq`; no test names `WrongOwner` | `owner/relocation.rs:14`, `:47`, `:578-579`, `:597-598`; `pipeline/owner.rs:89-92`; `owner/layout_inputs.rs:30-43` |
| An element slot at its last generation refuses its removal with a panic | `crates/flui-view/src/tree/element_tree.rs:194-203` |
| `UiRuntimeId` has one mint in a process | `crates/flui-runtime/src/runtime_services.rs:357-380` |

No code was built for this record: the costs below are read from these sources and computed.

The defect is not one method. A bare `RenderId` is accepted by every by-id entry of a second
owner, the mint of a capability among them, and the documents say the opposite. How does an owner
tell its own render id from another owner's, in every by-id method, without a byte per id or an
instruction per resolve?

## Decision drivers

- The contract is already written: a stale, foreign or detached id has no capability and names
  no node. The code and the four comments must agree, in one place and not in 52 methods.
- An id is 64 bits. AccessKit's `NodeId` is `u64` and names a text run by a bare id
  (ADR-0320, drivers), and a wider id costs every child list, queue and side table of the frame
  path.
- The resolve is on every access of the frame path. Rendering is under the render-scaling
  budgets, so the fix adds no load, no compare and no field per node.
- The answer is exact. ADR-0313 holds that no id is minted twice for one slot; an owner check
  that is right with a probability is a weaker rule beside it.
- Owners are created at run time, one per presentation, and ids rest in elements, queues and
  `'static` handles and cross threads as plain values. A lexical brand cannot follow them.
- Exhaustion is a typed outcome or a closed slot, never a wrap (ADR-0313 §1).
- What leaves the process keeps its form: an agent handle reads `e12`, an AccessKit id is the
  number a platform already holds, and neither depends on the order owners were created in.

## Considered options

1. **Sealed generations.** The owner's seal lives in the high bits of the 31-bit generation
   word, the ledger stores the whole word, and the existing compare refuses a foreign id.
2. **The documents state what the code does.** `RenderId` is declared owner-local, the word
   "foreign" leaves the four comments, and a caller that mixes owners gets what it asked for.
3. **A wider id.** An owner id beside the slot and generation, in 96 or 128 bits, compared at
   each resolve.
4. **Capabilities only.** The cross-thread handle is minted from the owner-local capability a
   node receives at `attach`, and the by-id mints leave the public API.
5. **A random or per-owner first generation.** Each owner starts its slots at a base drawn at
   construction.
6. **A lifetime brand.** An owner and its ids share an invariant lifetime, as GhostCell and
   `qcell::LCell` do.
7. **Process-unique ids that are not slot indexes.** One counter mints every id of the process
   and a tree finds a node through a hash table.

## Decision

Chosen option: 1, because it is the only one that closes every by-id method at once with the
compare that is already there, in the 64 bits the platform fixes, and with an exact answer.

The packed key of a sealed domain:

```text
 63          62 .. 51      50 .. 32      31 .. 0
 DOMAIN_BIT  seal (12)     count (19)    slot (32)
 always 0    1..=4095      1..=524287
```

### §1. In a sealed domain the generation word is a seal and a count

```rust
// flui_foundation::generation
pub const SEAL_BITS: u32 = 12;
pub const COUNT_BITS: u32 = 31 - SEAL_BITS;             // 19
pub struct ArenaSeal(NonZeroU16);                       // 1..=4095

// flui_foundation::id
pub trait Marker: 'static + Debug { const SEALED: bool = false; }   // `markers::Render`: true
impl<T: Marker> GenId<T> {
    pub fn seal(self) -> Option<ArenaSeal>;             // None for an unsealed domain or a fixture id
    pub fn count(self) -> u32;                          // the word without its seal
    pub fn name(self) -> SlotName;                      // §4
}
```

- `Generation` stays the 31-bit word of ADR-0320 §1: its type, `LAST`, `try_from`, `new_gen`,
  `from_u64` and the niche of `Option<RenderId>` are as they are. The seal is the word's high
  12 bits and the count its low 19, 1-based; count 0 is never minted.
- Seal 0 is never leased. `RenderId::new(n)`, an id built from `Generation::FIRST` and every id
  of an unsealed ledger therefore name no node of any render owner: a fixture id is stale in
  every tree.
- `Debug` and `Display` of a key whose marker is sealed print the seal and the count apart
  (`GenId<Render>(index=0, seal=3, generation=1)`).

**The split is 12 and 19.** The two sides fail differently. Running out of seals refuses a new
owner, a typed error an application sees. Running out of counts closes one slot, which costs its
bytes (at most 208 of node, its header and 4 of ledger) and nothing else. The bits therefore go
to the side whose exhaustion is a refusal, as long as the other side stays far from a session's
reach:

| Split | Live owners | Ids a slot carries, fresh seal | Guaranteed by a lease (§3) | First closed slot at 120 Hz, one recycle a frame | A criterion `SmallInput` batch of owners is refused below a routine of |
|---|---|---|---|---|---|
| **12 / 19** | 4 095 | 524 287 | 262 144 | 73 min, 36 min on the worst lease | 2.4 µs |
| 11 / 20 | 2 047 | 1 048 575 | 524 288 | 2.4 h, 73 min | 4.8 µs |
| 10 / 21 | 1 023 | 2 097 151 | 1 048 576 | 4.9 h, 2.4 h | 9.7 µs |

A day of one slot recycled every frame at 120 Hz closes 20, 10 or 5 slots, under 5 KiB in each
row. The product of the two sides is the same in every row, so the number of owner lifetimes a
process has is too (§3). The last column is the one place a row is reached in this repository:
criterion holds `ceil(iterations / 10)` inputs alive at once for `BatchSize::SmallInput`
(`criterion-rs/criterion.rs@7f0d7455 src/lib.rs:242-246`), its default measurement is 5 s over
100 linear samples (`src/lib.rs:418-424`, `:1419-1425`), and 17 benches in four files batch
inputs that hold an owner (`crates/flui-rendering/benches/{layout,paint,intrinsic_parent_data}.rs`,
`crates/flui-view/benches/scoped_build_drain.rs`).

### §2. `SealedGenSlots` stores the whole word, so the resolve does not change

```rust
// flui_foundation::generation
pub struct SealedGenSlots { /* the live word per slot, and the lease */ }   // not Clone, no Default
impl SealedGenSlots {
    pub fn new(lease: SealLease) -> Self;
    pub fn mint_fresh(&mut self) -> Generation;                 // seal, count = floor + 1
    pub fn mint_recycled(&mut self, slot: u32) -> Generation;
    pub fn generation(&self, slot: u32) -> Option<Generation>;  // the word a resolve compares
    pub fn peek(&self, slot: u32) -> Option<Release>;           // None at the seal's last count
    pub fn commit(&mut self, release: Release);
    pub fn slot_count(&self) -> usize;
    pub fn named(&self, name: SlotName) -> Option<Generation>;  // §4
}
```

- `NodeSlab` holds a `SealedGenSlots` where it holds a `GenSlots`. `names_occupant` is not
  edited: it compares the id's word with the ledger's, and another owner's id carries another
  seal, so it fails as a stale id does. No by-id method gains a check and no owner tag is
  compared beside the id.
- The tables that index by slot outside the slab already compare what they stored, the id or
  its word: `Attachment::holds` (`crates/flui-rendering/src/pipeline/local_invalidation.rs:44-46`),
  the learned reaches (`pipeline/owner/paint/reach.rs:516-517`, `:576-581`) and the slot-keyed
  sets of `flui_foundation` (`SlotIndex::find`, `crates/flui-foundation/src/slot_table.rs:73-76`).
  A `SlotSet` replaces a member of the same slot and another word, so a foreign id must fail the
  tree's resolve before it is queued; the mark paths resolve first, and the test of the Targets
  table holds a row for each.
- The step stays inside the seal: `peek` answers `None` at count 524 287 and the slab retires
  the slot, as it does today at `Generation::LAST` (ADR-0313 §2). `Generation::next` is not the
  sealed step.
- `GenSlots` stays as it is for an arena this record does not seal (§6). A sealed ledger is not
  `Clone`: a copy would be a second arena on one seal.
- `Drop` returns the lease with the highest count any slot carries. The slab declares its slots
  before its ledger, so a node's `Drop` runs while the seal is still leased.

### §3. A seal is leased from its domain's table and returns with a floor

```rust
// flui_foundation::generation
pub struct SealPool { /* [AtomicU32; 1 << SEAL_BITS]: a floor and a leased bit per seal */ }
impl SealPool {
    pub const fn new() -> Self;
    pub fn lease(&'static self) -> Result<SealLease, IdExhausted>;
}
pub struct SealLease { /* the pool, the seal, the floor it was leased at */ }   // Send, not Clone

// flui-rendering
static RENDER_SEALS: SealPool = SealPool::new();
impl RenderTree    { pub fn try_new() -> Result<Self, IdExhausted>; }
impl PipelineOwner { pub fn try_new(text: TextContextHandle) -> Result<Self, IdExhausted>; }
```

- **Two live arenas never share a seal.** `lease` sets the seal's leased bit by compare-exchange
  and the lease clears it when it drops.
- **A later arena on a seal starts above the earlier one.** A returned seal keeps its floor, the
  highest count the arena's slots carried, and the next lease mints from `floor + 1`. Equal ids
  therefore mean one arena, one slot and one generation, with no probability in it.
- **A seal past half its counts is spent.** A seal returned with a floor above 262 143 is never
  leased again. Without this a late lease would close each slot at its first release. Every
  lease so gives each of its slots at least 262 144 ids, and a process has at least
  4 095 × 262 144 (about 1.07 × 10⁹) arena lifetimes; a lifetime that recycles its hottest slot
  `r` times uses `r + 1` of a seal's counts.
- **The lowest floor is leased first, then the lowest seal.** The first 4 095 arenas of a
  process start at count 1, so the names of §4 read as they do today.
- **The table is the process's, not a thread's.** A `RenderId` is `Send`, so seals are unique in
  the process. A pool kept per thread loses its returned seals when the thread ends, and a test
  binary that runs each test on a thread of its own would spend 4 095 seals in 4 095 tests.
- **No lock and no allocation.** A lease scans 4 095 atomics and a return stores one. The table
  is 16 KiB of zeroed static data per sealed domain.
- `RENDER_SEALS` is process-global state that is neither immutable nor a counter of ADR-0097 §2's
  class. Accepting this record adds "the seal table of a sealed id domain" to that list, as
  ADR-0419 §3 added `OWNER_VALUES`.
- `RenderTree` loses `Default`. `PipelineOwner::new` and `RenderTree::new` stay for their 264 and
  18 call sites and panic with a message that names `try_new`. The three callers of
  `PipelineOwner::new` outside tests use the `try_` form. `PresentationFactory::assemble`
  (`crates/flui-runtime/src/ui_runtime/presentation_factory.rs:81-121`, for
  `presentation/assembly.rs:129`) creates the owner before it mints the presentation's identity
  and answers `Err(window)` with the untouched window, the refusal it already gives a retired
  scheduler. `RenderingBinding::new` (`crates/flui-runtime/src/renderer_binding.rs:152-154`) and
  `PluginPipeline::mount` (`crates/flui-sdk/src/hooks/plugin_pipeline.rs:103-120`) each gain a
  `try_` twin that passes the refusal on.

### §4. Outside its owner a render object is named by its slot and count

```rust
// flui_foundation::generation
pub struct SlotName { pub slot: u32, pub count: u32 }   // as_u64() == (count << 32) | slot
impl SlotName { pub const fn as_u64(self) -> u64; pub const fn from_u64(packed: u64) -> Option<Self>; }

// flui-rendering
impl PipelineOwner { pub fn render_id_named(&self, name: SlotName) -> Option<RenderId>; }
```

- A seal is an address inside one process run. It reaches no platform, wire or recorded text.
  `AccessibilityNodeId::from(RenderId)` is the name's packed value, and with it AccessKit's
  `NodeId`, the agent's `ElementId` (`e12`, `e12.3`) and the inspector's link (`r12`, `r12.3`)
  keep the numbers and texts they have for an arena leased at floor 0. A synthetic identity still
  sets `DOMAIN_BIT` and a name never does (ADR-0320 §2).
- A name that comes back is resolved by the window it was sent to. `render_id_named` reads the
  ledger and answers the owner's own id only while the slot is occupied and carries that count;
  a name whose count has passed is gone, as a stale handle is today. It replaces
  `RenderId::from_u64(element.as_u64())` (`crates/flui-testing/src/frame.rs:407`,
  `tester.rs:684`) and is how a parsed `Link::Render` reaches a node.
- The forward direction needs no owner, so no seam keeps a copy of a seal or a floor.
- On a seal's later lease the first occupant of a slot has a count above 1 and reads `e12.58`,
  not `e12`. A handle is opaque to its client, and the protocol's sentence "`e12` the first"
  becomes "the one whose number is 1".

### §5. The relocation seal stays

`RelocationOwnerSeal` is not replaced by the `ArenaSeal`. A `DetachedRenderSubtrees` carries
structure and may hold no id, a `LayoutPremise` names no node, and either can outlive its owner,
after which the owner's `ArenaSeal` is leased to another. An allocation that the token keeps
alive cannot be reused under it; a 12-bit number can. Both `WrongOwner` refusals and
`accepts_layout_premise` get the test they lack (Confirmation).

### §6. Which arenas are sealed

- **The render slab, by this record.**
- **The element tree, by a later record.** It has the same defect: `resolve_index` compares the
  generation only (`crates/flui-view/src/tree/element_tree.rs:181-187`). It cannot take a 19-bit
  count as it stands, because its close refuses the removal with a panic where the render slab
  retires a slot, and 262 144 recycles of one slot are within a session's reach. Its record
  first decides a close that retires. Until then it keeps `GenSlots`, and `docs/gaps.md` names
  the open defect.
- **`UiRuntimeId`, never.** One counter mints every runtime incarnation of the process, so
  there is no second arena for an id to be foreign to. A second mint would reopen this.
- The signal graph, the synthetic semantics source, the scene's node slots and the engine's slot
  mint keep `GenSlots`. This record did not read their by-key entries for the same defect. A
  scene link already carries its lineage (`crates/flui-foundation/src/inspect/tree.rs:20-29`),
  and ADR-0320 records that two semantics sources mint equal values and rests on owner admission.

### §7. Failure paths

- **No seal is free** (4 095 live owners, or every seal spent): `SealPool::lease` answers
  `IdExhausted`, nothing is leased, and `try_new` returns it before any other state exists.
- **A slot reaches its seal's last count:** its removal retires it and every id of it keeps
  refusing. The owner's seal is then spent at its drop.
- **A panic.** `lease`, the sealed step and the ledger's `Drop` run no user code and hold no
  lock, so there is nothing to re-enter and no state to leave half-written. A caught panic
  between `peek` and `commit` steps nothing, as before. A node whose `Drop` creates an owner
  gets another seal, since its own is still leased.
- **A leaked owner** (`mem::forget`) keeps its seal leased for the life of the process: one seal
  lost and no id reused.
- **A lost race for a seal** rescans; each loss is another thread's lease, so the loop ends.
- **Arithmetic.** `SEAL_BITS + COUNT_BITS == 31` is a `const` assertion, the word is built in
  `u32` below `DOMAIN_BIT`, and `Generation::LAST` is seal 4 095 at count 524 287. A floor is at
  most 524 287 and fits its entry beside the leased bit.

### Targets

| Target | Bar | Held by |
|---|---|---|
| An id of another live owner | names no node and mints no capability in any by-id entry | `a_render_id_of_another_owner_resolves_nowhere` |
| An id of a dropped owner whose seal the receiver took | the same | `an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it` |
| Bytes per id, per child list, per node | 8, 24, 0 added | the `const` assertions of `id.rs:875-879` and `links.rs:16-17`; `render_node_slot_stays_within_its_budget` |
| Work per resolve | the same load and compare; no perf baseline file is edited | `perf_the_first_frame_of_1000_rows`, the three `perf_scaling_*` scenarios of `crates/flui-rendering/tests/perf.rs` |
| A lease and its return | no allocation, no lock, under 10 µs the pair | `a_seal_lease_asks_nothing_of_the_heap`; the bench `seal_lease_and_return` |
| Live owners in a process | 4 095, the next a typed refusal | `the_lease_after_the_last_seal_is_a_typed_refusal` |
| Ids a slot carries in any lease | at least 262 144 | `a_seal_returned_past_half_its_counts_is_never_leased_again` |
| Names outside the owner | `e12`, `r12` and the AccessKit number unchanged at floor 0, equal for two owners' nodes at one slot and count | `a_render_object_is_named_outside_its_owner_by_slot_and_count` |
| Binary size | within the `size` job's limits; the table adds zeroed data only | CI's `size` job |

### Consequences

- Good, because the four comments become true with no edit, and every later by-id method of
  `PipelineOwner` is closed by construction.
- Good, because a fixture id resolves in no owner, which is what the fixtures that use one mean.
- Good, because two windows' render ids differ in logs and traces.
- Bad, because a render slot carries 524 287 ids where it carried 2³¹ − 1, so a slot can close
  within a session; the cost is its bytes.
- Bad, because a process holds at most 4 095 render owners at once, and a bench or a test that
  keeps more alive fails with `IdExhausted`.
- Bad, because `flui-rendering` gains a static, its first.
- Bad, because `PipelineOwner::new` keeps a panic for a failure a caller can reach, where
  `docs/PANIC-POLICY.md` allows a panicking twin for a misused handle. Its callers are tests,
  benches and doctests; removing it is 264 edits that close no defect.
- Bad, because the packed `RenderId` and the accessibility id are no longer one number: code
  that converted between them by value goes through `name` and `render_id_named`.
- Neutral, because an id of an earlier process run is not told apart: seals start again at 1.

### Confirmation

- **The compiler.** `SealedGenSlots` and `SealLease` are not `Clone`
  (`tests/ui/a_sealed_ledger_cannot_be_cloned.rs` of `flui-foundation`); the `const` assertions
  of §7 and of the Targets table; `RenderTree` has no `Default`.
- **Tests of `flui-foundation`** (`tests/generation.rs`, `tests/heap_counting.rs`):
  `two_sealed_ledgers_never_mint_one_word`,
  `a_later_ledger_on_one_seal_starts_above_every_word_of_the_earlier`,
  `a_seal_returned_past_half_its_counts_is_never_leased_again`,
  `a_sealed_slot_closes_at_its_seals_last_count`,
  `the_lease_after_the_last_seal_is_a_typed_refusal`, `a_leaked_ledger_keeps_its_seal_leased`,
  `leases_taken_on_many_threads_are_distinct`, `a_fixture_id_names_no_slot_of_a_sealed_ledger`,
  `a_seal_lease_asks_nothing_of_the_heap`.
- **Tests of `flui-rendering`.** `a_render_id_of_another_owner_resolves_nowhere`: two owners,
  `id_a.index() == id_b.index()`, `id_a != id_b`, and a row for each place an id becomes a slot
  (`NodeSlab::get`, `get_mut`, `remove`, `parent`, `TreeLease::slot`, the local inbox, the
  learned reaches), reached through public methods: both mints answer `None`, the marks and a
  drained request leave the other owner clean, a query answers `NodeNotFound`.
  `an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it`.
  `a_detached_batch_and_a_layout_premise_of_another_owner_are_refused`.
  `a_render_object_is_named_outside_its_owner_by_slot_and_count`.
- **A test of `flui-runtime`:** `a_presentation_is_refused_with_its_window_when_no_seal_is_free`.
- **CI.** The `size` job; `gh workflow run Perf --ref <branch>` with no baseline file in the
  diff; the 17 benches of §1 run once, with a `BatchSize` that names its count where a batch
  can pass 4 095.

### Migration

- `flui-foundation`: the shapes of §1 to §4. `flui-rendering`: the slab's ledger, `try_new`,
  `RENDER_SEALS`, `render_id_named`, and `age_free_head` seeds the seal's last count.
- `RenderId::new(` has 650 sites in 114 files. They are fixture ids of queues and caches; the 56
  sites in the 7 files that also build an owner or a tree are read one by one.
- The seams of §4: `identity.rs:48-56`, `inspect/tree.rs:64-68`, `inspect/link_text.rs:63-66`,
  `flui-testing/src/frame.rs:407`, `tester.rs:684`.
- When this record is accepted it supersedes ADR-0313 §2 only for a sealed arena's first
  generation and the count at which its slot closes, and §3 only for the render tree's row;
  ADR-0320 §1 only for a sealed arena, whose 31-bit word holds a seal and a 19-bit count, and
  with it the record's statement that a render-backed accessibility id is the packed `RenderId`;
  and ADR-0097 §2 only for its list of permanent global state, which gains the seal table.
- The documents that teach the old rule are rewritten in the change that builds this one:
  "Slot generations" in `crates/flui-foundation/ARCHITECTURE.md` and the crate's `README.md`;
  "Render-tree storage uses a `NodeSlab`" in `crates/flui-rendering/ARCHITECTURE.md`; the handle's
  documentation in `crates/flui-protocol/src/tree.rs`; in `AGENTS.md` a "Current forms" row
  (a sealed domain's ledger is `SealedGenSlots`, not `GenSlots` with an owner check beside the
  id) and the seal table in the "No process-global state" rule; a `docs/gaps.md` entry for the
  element tree; a `changelog.d` fragment.

## Pros and cons of the options

### 1. Sealed generations

- Good, because the check is the compare every resolve already makes: 0 bytes per id and node,
  0 instructions, 16 bytes per owner.
- Good, because the answer is exact for live owners and, through the floor, for owners that
  came and went on one seal.
- Good, because the nearest published design does the same with wider fields: salsa marks each
  database with a `Nonce` from a process counter, packs `(nonce << 32) | index` into one
  `AtomicU64` and compares the nonce on every cached read
  (`salsa-rs/salsa@f7cb8dcb src/nonce.rs:15-44`, `src/zalsa.rs:64`,
  `src/ingredient_cache.rs:208-218`, `:238-239`).
- Bad, because the generation's range shrinks by 12 bits and a process-wide table appears.
- Bad, because names that leave the process need the two functions of §4.

Two forms of this option were weighed and left out. A slot that outruns its seal could take a
second seal, so no slot closes; it spends the seals that bound the number of owners to save
about 230 bytes per 524 287 recycles. A pool per thread needs no atomics; it loses seals with
its thread (§3).

### 2. The documents state what the code does

- Good, because it needs no code, no API change and no run-time cost.
- Bad, because a mixed-up id marks, queries or edits a node of the wrong presentation and
  nothing reports it; an application with two windows holds two owners on one thread, so the
  mix-up is one wrong variable away. slotmap, whose keys have this layout, calls the case "safe,
  but unspecified, and can not be detected at runtime, so it can lead to a hard to find bug"
  (`orlp/slotmap@2d56154b src/lib.rs:162-164`), and Bevy's `Entity` names no world
  (`bevyengine/bevy@a0577b5c crates/bevy_ecs/src/entity/mod.rs:424-432`).
- Bad, because the relocation token already treats owner identity as worth a check, so the crate
  would hold two rules.

### 3. A wider id

- Good, because the ranges of slot and generation stay whole and owners are unbounded.
- Bad, because 8 more bytes per id cost a node one of its two inline children
  (`storage/links.rs:14-17`), widen `DirtyRequest`, every queue and every slot-indexed record,
  and add a compare to each resolve.
- Bad, because AccessKit's `NodeId` is 64 bits, so the wide id stops at the platform anyway.
- Bad, because the frameworks that carry the owner beside the id do not check it where it
  counts: GPUI's `AnyEntity` holds a `Weak` of its map and compares it in a `debug_assert!`
  only (`zed-industries/gpui@ae352876 crates/gpui/src/app/entity_map.rs:347-350`, `:201-206`).
  `qcell::QCell` pays a `usize` per cell for the same run-time check
  (`uazu/qcell@a37533f6 src/lib.rs:212-217`).

### 4. Capabilities only

- Good, because a capability handed to a node at `attach` is bound to its owner by construction.
- Bad, because it closes two methods of 52: the marks, queries, edits and relocations still take
  a bare id, and the owner-local mint has to stay for `flui-view` and `flui-runtime`.
- Bad, because it removes public API to protect the one path that already cannot cross owners:
  a minted handle sends on its own owner's channel.

### 5. A random or per-owner first generation

- Good, because it costs nothing per id or resolve.
- Bad, because two bases `x` and `x + k` meet after `k` recycles of one slot: the check is right
  with a probability, beside a ledger whose rule is that no id is minted twice.
- Bad, because every test that names a generation becomes nondeterministic.

### 6. A lifetime brand

- Good, because a foreign id is a compile error and the check costs nothing at run time
  (Yanovski, Dang, Jung and Dreyer, "GhostCell: Separating Permissions from Data in Rust",
  ICFP 2021).
- Bad, because the brand is lexical: `LCellOwner::scope` and `generativity::make_guard!` (1.2.1)
  bind the owner inside a closure or a block, and `TCell` allows one owner per marker type
  (`uazu/qcell@a37533f6 src/lib.rs:212-226`). FLUI creates an owner per window at run time and
  keeps its ids in elements, queues, `'static` handles and other threads, so the brand would be
  erased at every one of those and the check would be a run-time one again.

### 7. Process-unique ids that are not slot indexes

- Good, because every id is unique in the process with no seal and no bound on owners. Masonry's
  `WidgetId` is a `NonZeroU64` from one `AtomicU64`
  (`linebender/xilem@ca9a62e3 masonry_core/src/core/widget.rs:42`, `:670-671`).
- Bad, because a resolve becomes a hash lookup where it is an index and a compare, on the path
  the render-scaling budgets count, and every slot-indexed side table (`SlotSet`, the local
  inbox, the learned reaches) loses its index.

## More information

- The defect report: <https://github.com/vanyastaff/flui/issues/1076>. Its acceptance tests are
  rows of `a_render_id_of_another_owner_resolves_nowhere`.
- A question for the owner: the split. 12 / 19 is chosen on the argument of §1, that seals are
  the side whose exhaustion refuses. 11 / 20 or 10 / 21 is right instead if a closed slot is
  judged worse than the table shows, for instance if a long-lived kiosk session should never
  spend its owner's seal. The split is two constants; changing it after ids are published in
  traces changes how those read and nothing else.
- Revisit when the element tree's record lands (the two ledgers should then share one form and
  one row of "Current forms"), when a process needs more than 4 095 render owners at once, when
  AccessKit's `NodeId` widens, or when a second mint of `UiRuntimeId` appears.
- Crate versions read for this record: salsa 0.29.0, slotmap 1.1.1 (the version `Cargo.lock`
  pins), criterion 0.8.2 (the same), qcell 0.5.5, generativity 1.2.1, bevy 0.20.1, accesskit
  0.25.2 (the same).
