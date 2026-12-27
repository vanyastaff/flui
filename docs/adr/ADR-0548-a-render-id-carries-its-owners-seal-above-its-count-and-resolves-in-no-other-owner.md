# ADR-0548: A render id carries its owner's seal above its count and resolves in no other owner

- **Status:** Proposed (2026-12-27)
- **Date:** 2026-12-27
- **Related:** [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (the `GenSlots`
  ledger; its §2 base and close and the render row of §3 are restated here for a sealed arena),
  [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) (a
  packed key reserves its top bit; §1's layout is restated here for a sealed key),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (process-global state; §3 here asks for one
  static per sealed domain), [ADR-0238](ADR-0238-flui-driver-protocol.md) (§4's handle text, whose
  suffix §4 here restates), [ADR-0190](ADR-0190-owner-local-render-invalidation.md) (the two
  by-id mints of an invalidation capability),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (a `RenderId` is a plain value that crosses threads),
  [ADR-0311](ADR-0311-development-reload-is-a-hook-the-application-installs.md) (a scene plugin
  is an image of its own, which §3 here meets),
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (§3's bound on instructions is the bar of the resolve)
- **Sources:** the workspace on main `ef77dfebb` (2026-12-27); `hawkw/sharded-slab@ed6e8230`
  (0.1.7), `salsa-rs/salsa@f7cb8dcb` (0.29.0), `zed-industries/gpui@ae352876`,
  `bevyengine/bevy@a0577b5c` (0.20.1), `linebender/xilem@ca9a62e3`, `orlp/slotmap@2d56154b`
  (1.1.1), `criterion-rs/criterion.rs@7f0d7455` (0.8.2), `uazu/qcell@a37533f6` (0.5.5), cited
  inline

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
| 52 public methods under `pipeline/owner.rs` and `pipeline/owner/` take a `RenderId`: 42 of `PipelineOwner`, 7 of `PipelineCell`, 2 of `RenderChildrenEdit`, 1 of `FramePass`. The slab has one resolve, which `get`, `get_mut`, `remove`, the header reads and the layout lease share | `rg` over the two paths; `storage/node_slab.rs:92-94`, `:151-183`, `:358-370` |
| One of the 52, `PipelineCell::with_teardown`, puts its members into a `SlotSet` unresolved, and a `SlotSet` replaces a member of the same slot and another word | `owner/cell.rs:474-500`; `owner/teardown.rs:49-58`; `crates/flui-foundation/src/slot_table.rs:263-296` |
| The by-id mint of the cross-thread handle has no caller outside tests; the owner-local mint has two | `crates/flui-view/src/element/sliver_adaptor.rs:746`, `crates/flui-runtime/src/renderer_binding.rs:56` |
| Files of 13 crates, one package and the facade name `RenderId`; a node holds two child ids inline in 24 bytes | `rg`; `crates/flui-rendering/src/storage/links.rs:14-17` |
| A `RenderNode` is at most 208 bytes, 216 where a debug build keeps its creation site; the slab refuses a slot past index 2³² − 1 with a panic | `render_node_slot_stays_within_its_budget`, `crates/flui-rendering/tests/layout_record.rs:11-19`; `storage/node_slab.rs:197-199` |
| The local inbox knows a slot's occupant by a 4-byte `Generation`, in an entry of 16 bytes | `crates/flui-rendering/src/pipeline/local_invalidation.rs:23-46` |
| A render object's accessibility id, AccessKit `NodeId`, agent handle and inspector link are the same packed number, and the two texts spell the generation after a dot (`e12.3`, `r12.3`) | `crates/flui-semantics/src/identity.rs:48-56`, `crates/flui-semantics/src/agent.rs:849-857`, `crates/flui-protocol/src/tree/handle.rs:35-47`, `crates/flui-foundation/src/inspect/tree.rs:64-68` |
| A hit path's render ids are looked up in the published tree by that number, and a parsed inspector link builds a `RenderId` from its text and resolves it in the tree | `crates/flui-semantics/src/agent/actionability.rs:352`; `crates/flui-foundation/src/inspect/link_text.rs:57-67`; `crates/flui-runtime/src/ui_runtime/agent_inspect.rs:370-388`; `crates/flui-rendering/src/inspect.rs:111-127` |
| Relocation tokens and layout premises carry an allocation-identity seal the owner compares with `Rc::ptr_eq`; no test names `WrongOwner` | `owner/relocation.rs:14`, `:47`, `:578-579`, `:597-598`; `pipeline/owner.rs:89-92`; `owner/layout_inputs.rs:30-43` |
| The primary presentation's owner is built in `UiRuntime::construct` after the scheduler's wake hook is installed, a later one in `PresentationFactory::assemble`, whose refusal `assemble_presentation` answers with `unreachable!` and `prepare_presentation` with `UnknownRuntime` | `crates/flui-runtime/src/ui_runtime/construct.rs:160`, `:186`; `presentation/assembly.rs:129`; `ui_runtime/presentation_factory.rs:81-121`; `ui_runtime/presentations.rs:165-167`; `crates/flui-runtime/src/owner.rs:352-355` |
| A scene plugin is an image with a `PipelineOwner` of its own, which the host reaches through `flui_app_build(width, height)` alone | `crates/flui-sdk/src/hooks/plugin_pipeline.rs:1-12`, `:119`; `packages/flui-hot-reload/ARCHITECTURE.md:79-88` |
| An element slot at its last generation refuses its removal with a panic | `crates/flui-view/src/tree/element_tree.rs:194-203` |
| `UiRuntimeId` has one mint in a process | `crates/flui-runtime/src/runtime_services.rs:357-380` |

No code was built for this record: the costs below are read from these sources and computed.

The defect is not one method. A bare `RenderId` is accepted by every by-id entry of a second
owner, the mint of a capability among them, and the documents say the opposite. How does an owner
tell its own render id from another owner's, in every by-id method, without a byte per id and
without a second look at memory per resolve?

## Decision drivers

- The contract is already written: a stale, foreign or detached id has no capability and names
  no node. The code and the four comments must agree, in one place and not in 52 methods.
- An id is 64 bits. AccessKit's `NodeId` is `u64` and names a text run by a bare id
  (ADR-0320, drivers), and a wider id costs every child list, queue and side table of the frame
  path.
- The resolve is on every access of the frame path, under the render-scaling budgets. The fix
  adds no byte per id, node or slot, no branch, and no read beyond the ledger a resolve reads
  today.
- The answer is exact. ADR-0313 holds that no id is minted twice for one slot; an owner check
  that is right with a probability is a weaker rule beside it.
- Owners are created at run time, one per presentation, and ids rest in elements, queues and
  `'static` handles and cross threads as plain values. A lexical brand cannot follow them.
- Exhaustion is a typed outcome or a closed slot, never a wrap (ADR-0313 §1), and it stays out of
  the reach of a process that runs for months and keeps replacing its presentations: a kiosk, a
  wall of windows, an Android process across activity recreations.
- What leaves the process keeps its form: an agent handle reads `e12`, an AccessKit id is the
  number a platform already holds, and the seal, which depends on the order owners were created
  in, is part of neither.
- A rule is a type first (ADR-0303): a conversion between an id and a published number that the
  decision forbids does not compile.

## Considered options

1. **A seal above the count, in bits the slot half does not use.** The key is a 12-bit seal, a
   25-bit count and a 26-bit slot; the ledger stores the count and a resolve compares seal and
   count in one compare.
2. **A seal inside the 31-bit generation word.** The seal takes the word's high 12 bits, the
   count keeps 19, the slot stays 32 bits, and the existing compare of `Generation` refuses a
   foreign id unchanged.
3. **The documents state what the code does.** `RenderId` is declared owner-local, the word
   "foreign" leaves the four comments, and a caller that mixes owners gets what it asked for.
4. **A wider id.** An owner id beside the slot and generation, in 96 or 128 bits, compared at
   each resolve.
5. **Capabilities only.** The cross-thread handle is minted from the owner-local capability a
   node receives at `attach`, and the by-id mints leave the public API.
6. **A random or per-owner first generation.** Each owner starts its slots at a base drawn at
   construction.
7. **A lifetime brand.** An owner and its ids share an invariant lifetime, as GhostCell and
   `qcell::LCell` do.
8. **Process-unique ids that are not slot indexes.** One counter mints every id of the process
   and a tree finds a node through a hash table.

## Decision

Chosen option: 1, because it closes every by-id method with the one compare a resolve makes, in
the 64 bits the platform fixes and with an exact answer, and gives a process 64 times the counts
of option 2 for one XOR per resolve.

The packed key of a sealed domain:

```text
 63          62 .. 51      50 .. 26        25 .. 0
 DOMAIN_BIT  seal (12)     count (25)      slot (26)
 always 0    1..=4095      1..=33554431    0..=67108863
```

### §1. A sealed key is a seal, a count and a slot

```rust
// flui_foundation::generation
pub const SEAL_BITS: u32 = 12;
pub const COUNT_BITS: u32 = 25;
pub const SEALED_SLOT_BITS: u32 = 63 - SEAL_BITS - COUNT_BITS;    // 26
pub struct ArenaSeal(NonZeroU16);                                  // 1..=4095
pub struct SealedCount(/* the seal and the count, 37 bits, non-zero */);

// flui_foundation::id
pub trait Marker: 'static + Debug { const SLOT_BITS: u32 = 32; }
pub trait PlainDomain: Marker {}      // every marker of today but `markers::Render`
pub trait SealedDomain: Marker {}     // `markers::Render`, with SLOT_BITS = SEALED_SLOT_BITS

impl<T: Marker> GenId<T> { pub fn new(n: usize) -> Self; pub fn index(self) -> u32; }
impl<T: PlainDomain> GenId<T> {       // as today
    pub fn new_gen(index: u32, generation: Generation) -> Self;
    pub fn generation(self) -> Generation;
    pub fn as_u64(self) -> u64;
    pub fn from_u64(packed: u64) -> Option<Self>;
}
impl<T: SealedDomain> GenId<T> {
    pub fn seal(self) -> Option<ArenaSeal>;           // None for a fixture id
    pub fn sealed_count(self) -> SealedCount;         // what a table indexed by slot stores
    pub fn name(self) -> SlotName;                    // §4
    pub fn bits(self) -> u64;                         // the whole word: a key inside this process
    pub fn fixture(slot: u32, count: u32) -> Self;    // seal 0
}
```

- A plain key keeps the layout and the `Generation` of ADR-0320 §1, and nothing of an unsealed
  domain changes. `index` masks `SLOT_BITS`, a constant of the marker.
- In a sealed key the seal and the count together tell one occupant of a slot from every other
  in the process, and `SealedCount` is that pair. A count is 1-based; count 0 is never minted.
- A sealed key has no `generation`: a count without its seal is a name (§4), not an identity,
  and a table that stored it would accept another owner's id. It has no `as_u64` and no
  `from_u64`: its packed word is not a number anything outside the process holds (§4). `bits`
  is the word as a key inside the process, as the scene's pairing key uses it
  (`crates/flui-layer/src/scene/footprint.rs:571`), and `Hash`, `Eq` and `Ord` read the same
  word.
- Seal 0 is never leased. `RenderId::new(n)` and `fixture` build seal 0, so they name no node of
  any render owner: a fixture id is stale in every tree.
- `Debug` and `Display` of a sealed key print the seal apart from the slot and the count
  (`GenId<Render>(index=0, seal=3, count=1)`). A trace field prints one of the two.

**The layout is 12, 25 and 26.** The slot half of today's key is 32 bits, and a tree that draws
uses few of them: 2²⁶ slots are 13.0 GiB of nodes at 208 bytes, and at the 11 400 instructions a
node of `first_frame_1000_rows` costs (22 840 560 for 2 001 nodes,
`crates/flui-rendering/perf/baseline/first_frame_1000_rows.toml`) a first frame of minutes. The
six bits above go to the count. The three sides then fail differently. Running out of seals
refuses a new owner, a typed error an application sees. Running out of counts closes one slot,
which costs its bytes, under 300: the slot with its header and a node of at most 216, 4 of
ledger, 16 of the local inbox and 4 in each `SlotIndex` that reached it. Running out of slots
refuses a node. The seal keeps 12 bits because its exhaustion is the one an application can
meet with a tree that still draws, and the count takes what the slot gives up:

| Seal / count / slot | Live owners | Ids a slot carries, fresh seal | Guaranteed by a lease (§3) | First closed slot at 120 Hz, one recycle a frame | Counts a table gives before no seal is left (§3), at 120 Hz in one owner | Slots of a tree |
|---|---|---|---|---|---|---|
| **12 / 25 / 26** | 4 095 | 33 554 431 | 16 777 216 | 77.7 h, 38.8 h on the worst lease | 6.87 × 10¹⁰, 18.1 years | 2²⁶, 13.0 GiB of nodes |
| 12 / 19 / 32 (option 2) | 4 095 | 524 287 | 262 144 | 73 min, 36 min | 1.07 × 10⁹, 103 days | 2³², 832 GiB |
| 12 / 23 / 28 | 4 095 | 8 388 607 | 4 194 304 | 19.4 h, 9.7 h | 1.72 × 10¹⁰, 4.5 years | 2²⁸, 52.0 GiB |
| 12 / 27 / 24 | 4 095 | 134 217 727 | 67 108 864 | 12.9 days, 6.5 days | 2.75 × 10¹¹, 72.6 years | 2²⁴, 3.25 GiB |
| 10 / 27 / 26 | 1 023 | 134 217 727 | 67 108 864 | 12.9 days, 6.5 days | 6.87 × 10¹⁰, 18.1 years | 2²⁶ |
| 14 / 23 / 26 | 16 383 | 8 388 607 | 4 194 304 | 19.4 h, 9.7 h | 6.87 × 10¹⁰, 18.1 years | 2²⁶ |

A day of one slot recycled every frame at 120 Hz closes a third of a slot on a fresh seal. The
sixth column depends on the slot width alone: the seal and the count share what the slot leaves.
24 bits of slot are within the reach of a tree that is built and never drawn, and 28 leave a
quarter of the counts for a bound of 52.0 GiB of nodes. No width of seal holds a fast bench:
criterion keeps `ceil(iterations / 10)` inputs alive at once for `BatchSize::SmallInput`
(`criterion-rs/criterion.rs@7f0d7455 src/lib.rs:242-244`, `src/bencher.rs:240-276`) and its
warm-up doubles the iterations until 3 s have passed, setup included (`src/routine.rs:279-304`,
`src/lib.rs:423`). A bench whose whole iteration, with setup and drop, takes 45.8 µs or less
therefore holds 6 554 owners in the round of 65 536 iterations, and 16 383 seals move that bound
to 11.4 µs. 17 benches in four files batch inputs that hold an owner
(`crates/flui-rendering/benches/{layout,paint,intrinsic_parent_data}.rs`,
`crates/flui-view/benches/scoped_build_drain.rs`); they bound their batch (Migration).

### §2. `SealedGenSlots` stores the count, and one compare reads seal and count

```rust
// flui_foundation::generation
pub struct SealedGenSlots<T: SealedDomain> {
    /* the lease, the seal in its place in a key, the highest count minted, a count per slot */
}                                                                  // not Clone, no Default
impl<T: SealedDomain> SealedGenSlots<T> {
    pub fn new(lease: SealLease) -> Self;
    pub fn mint_fresh(&mut self) -> Result<GenId<T>, SlotsExhausted>;   // count = floor + 1
    pub fn mint_recycled(&mut self, slot: u32) -> GenId<T>;
    pub fn carries(&self, id: GenId<T>) -> bool;                // the compare of a resolve
    pub fn id_at(&self, slot: u32) -> Option<GenId<T>>;
    pub fn peek(&self, slot: u32) -> Option<Release>;           // None at the last count
    pub fn commit(&mut self, release: Release);
    pub fn slot_count(&self) -> usize;
    pub fn named(&self, name: SlotName) -> Option<GenId<T>>;    // §4
    #[cfg(any(test, feature = "testing"))]
    pub fn seed_count(&mut self, slot: u32, count: u32);
}

// flui-rendering::storage
pub(crate) struct Held(RenderId);                               // a `SlotKey`
impl RenderTree { pub(crate) fn held(&self, id: RenderId) -> Option<Held>; }
```

- `NodeSlab` holds a `SealedGenSlots<Render>` where it holds a `GenSlots`, and `names_occupant`
  is `occupied && ledger.carries(id)`. `carries` compares the count stored for `id.index()`
  with `(id.bits() ^ seal_bits) >> SEALED_SLOT_BITS`: the XOR clears the ledger's own seal and
  leaves a bit above the count for any other, a fixture's seal 0 among them, so the value
  equals no stored count. Against today's resolve that is one XOR with a word of the ledger's
  header, beside the `Vec` the resolve reads, and a mask where there is a truncation. No by-id
  method gains a check, and the ledger stays 4 bytes per slot.
- A table that indexes by slot outside the slab stores what tells the occupant: the id, as the
  learned reaches do (`pipeline/owner/paint/reach.rs:516-517`, `:576-581`) and as
  `SlotIndex::find` compares (`crates/flui-foundation/src/slot_table.rs:73-76`), or the
  `SealedCount`. The local inbox stores a `Generation` today
  (`pipeline/local_invalidation.rs:27`, `:44-46`): it stores the `SealedCount` and its three
  flags in one `u64` and stays 16 bytes, which its `const` assertion holds (`:41`). A later
  table cannot store less by mistake, since a sealed key offers no count but as a name.
- An id enters a slot-keyed set of the owner only after the tree resolved it, because a
  `SlotSet` replaces a member of the same slot and another word. `Held` has no constructor but
  `RenderTree::held`, and the teardown's members are a `SlotSet<Held>`: a foreign or stale
  member of `with_teardown` is dropped at `begin_teardown` and evicts nothing. The dirty lists
  and the paint queue sit behind a resolve today (`pipeline/scheduler.rs:275-281`, `:390-397`)
  and the test of the Targets table holds a row for each.
- The step stays inside the seal: `peek` answers `None` at count 33 554 431 and the slab retires
  the slot, as it does today at `Generation::LAST` (ADR-0313 §2).
- `mint_fresh` refuses a slot past index 2²⁶ − 1 with `SlotsExhausted`, and the slab answers it
  with the panic it has today past index 2³² − 1 (`storage/node_slab.rs:197-199`), naming the
  bound.
- The ledger keeps the highest count it minted, updated at each mint, and its `Drop` returns
  the lease with it and reads no slot. The slab declares its slots before its ledger, so a
  node's `Drop` runs while the seal is still leased.
- `GenSlots` stays as it is for an arena this record does not seal (§6). A sealed ledger is not
  `Clone`: a copy would be a second arena on one seal. `seed_count` is what `age_free_head`
  seeds a slot's last count with.

### §3. A seal is leased from a table and returns with a floor

```rust
// flui_foundation::generation
pub struct SealPool { /* [AtomicU32; 1 << SEAL_BITS]: a floor and a leased bit per seal */ }
impl SealPool {
    pub const fn new() -> Self;
    pub fn lease(&'static self) -> Result<SealLease, SealRefused>;
}
pub struct SealLease { /* the pool, the seal, the floor it was leased at */ }   // Send, not Clone
pub enum SealRefused {
    AllLeased,    // no seal is free and one is leased: an arena that drops may free one
    AllSpent,     // no seal is leased and none can be: nothing in this process frees one
}

// flui-rendering
static RENDER_SEALS: SealPool = SealPool::new();
impl RenderTree {
    pub fn try_new() -> Result<Self, SealRefused>;
    pub fn try_with_capacity(capacity: usize) -> Result<Self, SealRefused>;
}
impl PipelineOwner {
    pub fn try_new(text: TextContextHandle) -> Result<Self, SealRefused>;
    pub fn try_new_with_capacity(capacity: usize, text: TextContextHandle)
        -> Result<Self, SealRefused>;
    pub fn try_new_in(text: TextContextHandle, seals: &'static SealPool)
        -> Result<Self, SealRefused>;
}

// flui-runtime
pub struct RefusedAssembly { pub window: PresentationWindow, pub reason: AssemblyRefusal }
pub enum AssemblyRefusal { RuntimeRetired, RenderOwners(SealRefused) }
impl PresentationFactory {
    pub fn assemble(&self, window: PresentationWindow)
        -> Result<PresentationState, RefusedAssembly>;
}
// `UiRuntimeError` and `PublicationError` each gain `RenderOwners(SealRefused)`.
```

- **Two live arenas never share a seal.** `lease` sets the seal's leased bit by compare-exchange
  and the lease clears it when it drops.
- **A later arena on a seal starts above the earlier one.** A returned seal keeps its floor, the
  highest count the arena minted, and the next lease mints from `floor + 1`. Equal ids
  therefore mean one arena, one slot and one count, with no probability in it.
- **A seal past half its counts is spent.** A seal returned with a floor above 16 777 215 is
  never leased again. Without this a late lease would close each slot at its first release.
  Every lease so gives each of its slots at least 16 777 216 ids.
- **What a table gives a process.** A lifetime that recycles its hottest slot `r` times uses
  `r + 1` of its seal's counts. One lifetime can spend its seal, so the number of lifetimes a
  table guarantees is 4 095. No seal is the last one before the lifetimes have together used
  4 095 × 2²⁴ counts, about 6.87 × 10¹⁰: 18.1 years of one owner that recycles one slot every
  frame at 120 Hz, and that time divided by their number for owners that do so at once. After
  that the table refuses for good (§7).
- **The lowest floor is leased first, then the lowest seal.** The first 4 095 arenas of a table
  start at count 1, so the names of §4 read as they do today.
- **The table is its image's.** `RENDER_SEALS` is a `static` of `flui-rendering`, and every
  image that links the crate has its own copy, the cost ADR-0097 names for any static. Inside
  one image a seal is unique across threads, as a `Send` id needs: a pool kept per thread loses
  its returned seals when the thread ends, and a test binary that runs each test on a thread of
  its own would spend 4 095 seals in 4 095 tests. A scene plugin is a second image, so its
  owner can hold a seal a host owner holds. The two meet in no by-id method: the host calls
  `flui_app_build(width, height)`, which carries no id in, and what comes back is a `Scene`,
  whose chunk owners the engine compares inside that scene's content
  (`crates/flui-engine/src/record/cache.rs:474-481`,
  `crates/flui-layer/src/scene/footprint.rs:571`) and resolves in no owner. `try_new_in` is how
  a host's table reaches another image once an entry point can carry one.
- **A second table is a second domain.** `try_new` leases from `RENDER_SEALS`. `try_new_in` is
  for a test that owns its table and for a host that hands its table to another image; two
  tables in one image mint equal ids, and a table is a `static` the "No process-global state"
  rule lists.
- **No lock and no allocation.** A lease is one pass over 4 095 atomics and one
  compare-exchange, and a return is one store. The table is 16 KiB of zeroed static data per
  sealed domain.
- **A refusal says which kind.** `AllSpent` is exact: a spent seal never changes. `AllLeased`
  is what a pass read, and under leases and returns on other threads a seal can come free
  behind it; on one thread it is exact, and a caller may ask again after an owner drops.
- `RENDER_SEALS` is process-global state that is neither immutable nor a counter of ADR-0097
  §2's classes. This record adds "the seal table of a sealed id domain" to that section's list
  of permanent state, as ADR-0419 §3 added `OWNER_VALUES`.
- **No constructor panics outside tests.** `RenderTree` loses `Default`.
  `PipelineOwner::new`, `new_with_capacity`, `RenderTree::new` and `with_capacity` exist under
  `cfg(any(test, feature = "testing"))` alone, for their 264 and 18 call sites in tests,
  benches, examples and the two kits (`crates/flui-rendering/src/testing/harness.rs:187`,
  `crates/flui-view/src/testing/lazy_page.rs:77`), where `docs/PANIC-POLICY.md` lets a panic
  be the report. The doc examples use `try_new`.
- **The runtime passes the refusal on, typed.** `PresentationState::new` takes the built
  owner and leases nothing. `UiRuntime::construct` builds the owner before it installs the
  scheduler's wake hook (`construct.rs:160`) and answers `UiRuntimeError::RenderOwners`.
  `PresentationFactory::assemble` builds it before it mints the presentation's identity and
  answers `RefusedAssembly` with the untouched window; what it refuses today is the reason
  `RuntimeRetired`. `assemble_presentation` returns that `Result` in place of its
  `unreachable!`, and `prepare_presentation` maps `RenderOwners` to
  `PublicationError::RenderOwners` and `RuntimeRetired` to `UnknownRuntime` as today. The
  runtime's services carry an optional table, which a test fills with its own; without one a
  presentation leases from `RENDER_SEALS` through `try_new`. `RenderingBinding::new`
  (`crates/flui-runtime/src/renderer_binding.rs:152-154`) and `PluginPipeline::mount`
  (`crates/flui-sdk/src/hooks/plugin_pipeline.rs:103-120`) return `Result<Self, SealRefused>`,
  and the entry `app_plugin!` generates answers null for it, a skipped frame, and mounts again
  at the next build.

### §4. Outside its owner a render object is named by its slot and count

```rust
// flui_foundation::generation
pub struct SlotName { /* slot: u32, count: u32 */ }     // as_u64() == (count << 32) | slot
impl SlotName {
    pub const fn new(slot: u32, count: u32) -> Option<Self>;    // None past a width, or count 0
    pub const fn slot(self) -> u32;
    pub const fn count(self) -> u32;
    pub const fn as_u64(self) -> u64;
    pub const fn from_u64(packed: u64) -> Option<Self>;
}

// flui_foundation::inspect
pub enum Link { Render(SlotName), /* the other variants as they are */ }
pub struct Links { pub render: Option<SlotName>, /* the other fields as they are */ }

// flui-rendering
impl PipelineOwner { pub fn render_id_named(&self, name: SlotName) -> Option<RenderId>; }
```

- A seal is an address inside one process run. It shows in `Debug`, `Display` and the trace
  fields of that run, and in nothing a platform or a client holds and hands back.
  `AccessibilityNodeId::from(RenderId)` is the name's packed value, and with it AccessKit's
  `NodeId`, the agent's `ElementId` (`e12`, `e12.3`) and the inspector's link (`r12`, `r12.3`)
  keep the numbers and texts they have for an arena leased at floor 0. A synthetic identity
  still sets `DOMAIN_BIT` and a name never does (ADR-0320 §2).
- **The split is in the types.** A `RenderId` has no packed value to publish and none to be
  built from (§1), so each seam goes through `name` one way and `render_id_named` the other, or
  does not compile: the hit path's lookup (`agent/actionability.rs:352`), `element_id_of`,
  `scroll_range_of` and `SemanticsNode::accessibility_id` through `AccessibilityNodeId::from`,
  the inspector's `InspectId::from(RenderId)` and `Link`'s `Display`, and the two kits that
  rebuilt an id from an element's number (`crates/flui-testing/src/frame.rs:407`,
  `tester.rs:684`).
- **A link holds a name.** `Link::Render` and `Links::render` hold a `SlotName`, so a parsed link
  equals the link that printed its text, and `r12` and no other text names count 1 of slot 12.
  The parser of a link refuses a slot past 2²⁶ − 1 and a suffix past 2²⁵ − 1, and a handle's
  number that `SlotName::from_u64` refuses names no render object.
- **A name that comes back is resolved by the window it was sent to.** `render_id_named` reads
  the ledger and answers the owner's own id only while the slot is occupied and carries that
  count; a name whose count has passed is gone, as a stale handle is today.
  `RenderInspect::node` resolves a link's name this way. A name carries no seal, so a window
  that is handed another window's name answers for its own tree: the window part of a handle
  (`w3/e12`) is what tells them apart, as today.
- The forward direction needs no owner, so no seam keeps a copy of a seal or a floor.
- On a seal's later lease the first occupant of a slot has a count above 1 and reads `e12.58`,
  not `e12`: past the 4 095th arena of a table a suffix carries what earlier arenas on that
  seal used. A handle is opaque to its client, and a new process starts every floor at 0, so a
  run still numbers its elements from the start. ADR-0238 §4's sentence that the suffix says
  which of the elements that stood in the place it is, where that is not the first, becomes:
  the suffix is the element's count, where that is not 1.

### §5. The relocation seal stays

`RelocationOwnerSeal` is not replaced by the `ArenaSeal`. A `DetachedRenderSubtrees` carries
structure and may hold no id, a `LayoutPremise` names no node, and either can outlive its owner,
after which the owner's `ArenaSeal` is leased to another. An allocation that the token keeps
alive cannot be reused under it; a 12-bit number can. Both `WrongOwner` refusals and
`accepts_layout_premise` get the test they lack (Confirmation).

### §6. Which arenas are sealed

- **The render slab, by this record.**
- **The element tree, by a later record.** It has the same defect: `resolve_index` compares the
  generation only (`crates/flui-view/src/tree/element_tree.rs:181-187`). Its close refuses the
  removal with a panic where the render slab retires a slot, and a lease guarantees a slot
  16 777 216 counts where the tree has 2³¹ − 1 today, so its record first decides whether that
  close retires. Until then it keeps `GenSlots`, and `docs/gaps.md` names the open defect.
- **`UiRuntimeId`, never.** One counter mints every runtime incarnation of the process, so
  there is no second arena for an id to be foreign to. A second mint would reopen this.
- The signal graph, the synthetic semantics source, the scene's node slots and the engine's slot
  mint keep `GenSlots`. This record did not read their by-key entries for the same defect. A
  scene link already carries its lineage (`crates/flui-foundation/src/inspect/tree.rs:20-29`),
  and ADR-0320 records that two semantics sources mint equal values and rests on owner admission.

### §7. Failure paths

- **No seal is free.** `SealPool::lease` answers `AllLeased` or `AllSpent`, nothing is leased,
  and `try_new` returns it before any other state exists. The runtime carries it to
  `UiRuntimeError::RenderOwners`, `RefusedAssembly` and `PublicationError::RenderOwners` (§3).
- **Every seal is spent.** The refusal is `AllSpent` for the rest of the process and nothing
  frees a seal: the owners that live go on, and no new one is created. It is reached after
  4 095 lifetimes at the earliest, each of which recycled one slot 16 777 215 times or more.
- **A slot reaches its seal's last count:** its removal retires it and every id of it keeps
  refusing. The owner's seal is then spent at its drop.
- **A tree reaches 2²⁶ slots:** the insert panics and names the bound. No frame is drawn of
  such a tree (§1).
- **A panic.** `lease`, the sealed step and the ledger's `Drop` run no user code and hold no
  lock, so there is nothing to re-enter and no state to leave half-written. A caught panic
  between `peek` and `commit` steps nothing, as before. A node whose `Drop` creates an owner
  gets another seal, since its own is still leased.
- **A leaked owner** (`mem::forget`) keeps its seal leased for the life of the process: one seal
  lost and no id reused.
- **A lost race for a seal** scans again; each loss is another thread's lease, so the loop ends.
- **A foreign or stale member of a teardown** is not a member: `begin_teardown` keeps what the
  tree holds (§2).
- **Arithmetic.** `SEAL_BITS + COUNT_BITS + SEALED_SLOT_BITS == 63` is a `const` assertion, a
  key is built in `u64` below `DOMAIN_BIT`, and the last key is seal 4 095 at count 33 554 431
  and slot 67 108 863. A floor is at most 33 554 431 and fits its entry beside the leased bit.
  A name's packed value keeps its count below bit 57, so it sets no `DOMAIN_BIT`.

### Targets

| Target | Bar | Held by |
|---|---|---|
| An id of another live owner | names no node, mints no capability and enters no set, in each of the 52 public by-id methods | `a_render_id_of_another_owner_resolves_nowhere` |
| An id of a dropped owner whose seal the receiver took | the same | `an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it` |
| Bytes per id, per child list, per node, per inbox entry | 8, 24, 0 added, 16 | the `const` assertions: `size_of::<RenderId>() == 8`, new beside `id.rs:875-879`; `links.rs:16-17`; `local_invalidation.rs:41`; and `render_node_slot_stays_within_its_budget` |
| Work per resolve | one XOR and one read of the ledger's header more: every counter of the scenarios equal, `instructions` inside the 3% ADR-0396 §3 allows, no baseline file in the diff | `perf_the_first_frame_of_1000_rows`, the three `perf_scaling_*` scenarios of `crates/flui-rendering/tests/perf.rs`, under `perf.yml` |
| A lease and its return | no allocation | `a_seal_lease_asks_nothing_of_the_heap` |
| Live owners on one table | 4 095, the next refused `AllLeased` | `the_lease_after_the_last_seal_is_refused_as_all_leased` |
| Ids a slot carries in any lease | at least 16 777 216 | `a_seal_returned_past_half_its_counts_is_never_leased_again` |
| A table whose every seal is spent | refuses `AllSpent` | `a_table_of_spent_seals_refuses_as_all_spent` |
| Names outside the owner | `e12`, `r12` and the AccessKit number unchanged at floor 0, equal for two owners' nodes at one slot and count | `a_render_object_is_named_outside_its_owner_by_slot_and_count` |
| A number published from a packed id, or an id built from one | does not compile | `tests/ui/a_sealed_id_has_no_packed_value.rs` |
| Binary size | within the `size` job's limits; the table adds zeroed data only | CI's `size` job |

### Consequences

- Good, because the four comments become true with no edit, and every later by-id method of
  `PipelineOwner` is closed by the resolve it already makes.
- Good, because a fixture id resolves in no owner, which is what the fixtures that use one mean.
- Good, because two windows' render ids differ in the logs and traces of a run.
- Good, because a mistaken conversion between an id and a published number is a compile error.
- Good, because a slot carries at least 16 777 216 ids in any lease, so the element tree can
  take the same form once its close is decided.
- Bad, because a process can lose the ability to create a render owner for good, once every
  seal of its table is spent (§3, §7): 18.1 years of one owner at the worst rate, and that
  divided by the number of owners that keep the rate at once.
- Bad, because a table holds at most 4 095 render owners at once, and a bench or a test that
  keeps more alive is refused.
- Bad, because a render tree holds at most 2²⁶ slots where it held 2³², and the bound is a
  panic.
- Bad, because a render slot carries 33 554 431 ids where it carried 2³¹ − 1, so a slot can
  close in a session of days; the cost is its bytes.
- Bad, because a sealed key has its own layout: `Generation` is no part of a `RenderId`, the
  local inbox repacks its entry, and a resolve gains an XOR.
- Bad, because `flui-rendering` gains a static, its first, and a second image has a second
  copy, so a plugin image's ids are not told from the host's (§3).
- Bad, because the packed `RenderId` and the accessibility id are no longer one number: code
  that converted between them by value goes through `name` and `render_id_named`.
- Bad, because past the 4 095th arena of a table a handle's suffix depends on what earlier
  arenas did (§4).
- Neutral, because an id of an earlier process run is not told apart: seals start again at 1.

### Confirmation

- **The compiler.** `tests/ui` of `flui-foundation`: `a_sealed_ledger_cannot_be_cloned.rs`,
  `a_seal_lease_cannot_be_cloned.rs`, `a_sealed_id_has_no_packed_value.rs` (no `as_u64`,
  `from_u64` or `generation` on a `RenderId`). `tests/compile_fail` of `flui-rendering`:
  `default_render_tree.rs`, beside `default_pipeline.rs`. The `const` assertions of §7 and of
  the Targets table. `Held` has one constructor.
- **Tests of `flui-foundation`** (`tests/generation.rs`, `tests/heap_counting.rs`,
  `tests/inspect.rs`), each on a table of its own:
  `two_sealed_ledgers_never_mint_one_key`,
  `a_later_ledger_on_one_seal_starts_above_every_count_of_the_earlier`,
  `a_seal_returned_past_half_its_counts_is_never_leased_again`,
  `the_lowest_floor_is_leased_first_then_the_lowest_seal`,
  `a_sealed_slot_closes_at_its_seals_last_count`,
  `the_lease_after_the_last_seal_is_refused_as_all_leased`,
  `a_table_of_spent_seals_refuses_as_all_spent`, `a_leaked_ledger_keeps_its_seal_leased`,
  `leases_taken_on_many_threads_are_distinct`, `a_fixture_id_names_no_slot_of_a_sealed_ledger`,
  `a_ledger_refuses_the_slot_past_its_width`, `a_seal_lease_asks_nothing_of_the_heap`,
  `a_parsed_render_link_equals_the_link_that_printed_it`,
  `a_link_refuses_a_count_no_name_carries`.
- **Tests of `flui-rendering`.** `a_render_id_of_another_owner_resolves_nowhere`: two owners,
  `id_a.index() == id_b.index()`, `id_a != id_b`, and one row for each of the 52 public by-id
  methods of the Context table, called with the other owner's id of an occupied slot: both
  mints answer `None`, the marks and a drained request leave the receiver clean, a query
  answers `NodeNotFound`, and `with_teardown(&[own, foreign], ..)` removes `own`.
  `an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it`, through `try_new_in`
  on a table whose other seals the test holds leased.
  `a_detached_batch_and_a_layout_premise_of_another_owner_are_refused`.
  `a_render_object_is_named_outside_its_owner_by_slot_and_count`.
- **Tests of the seams.** `flui-semantics`:
  `a_pointer_act_reaches_the_node_of_a_sealed_render_object`. `flui-runtime`:
  `a_rooted_render_inspection_finds_the_node_its_link_names`,
  `a_runtime_is_refused_as_render_owners_when_its_table_has_no_seal`,
  `a_presentation_is_refused_with_its_window_and_the_reason_when_its_table_has_no_seal`, the
  last two on a table the test filled. `flui-testing`:
  `a_found_element_resolves_to_its_render_object_through_its_name`.
- **CI.** The `size` job; `gh workflow run Perf --ref <branch>` with no baseline file in the
  diff; the 17 benches of §1 run once.

### Migration

- `flui-foundation`: the shapes of §1 to §4; `PlainDomain` for every marker but `Render`, the
  three outside the crate included (`crates/flui-engine/src/device/slot.rs:14`,
  `crates/flui-layer/src/scene/id.rs:114`, `crates/flui-semantics/src/regions.rs:66`).
  `flui-rendering`: the slab's ledger, the constructors, `RENDER_SEALS`, `render_id_named`,
  `Held`, the inbox entry. `flui-runtime`: the refusals of §3.
- Each `as_u64`, `from_u64`, `generation` and `new_gen` of a `RenderId` stops compiling and is
  decided where it stands: a name at a seam of §4, `Display` in a trace field, `bits` for a
  key, `fixture` in a test.
- `RenderId::new(` has 650 sites in 114 files. They are fixture ids of queues and caches; the 56
  sites in the 7 files that also build an owner or a tree are read one by one.
- The 17 benches of §1 name a batch that holds fewer than 4 095 inputs
  (`BatchSize::NumIterations` or `PerIteration`). Seven crates whose tests call
  `PipelineOwner::new` build `flui-rendering` with `testing` already; `packages/flui-devtools`
  (`tests/tree_observer_inspector.rs:136`) does not and uses `try_new`.
- **Sections this record replaces.** ADR-0313 §2 only for a sealed arena's first count and the
  count at which its slot closes, and §3 only for the render tree's row. ADR-0320 §1 only for a
  sealed key, whose 63 bits are a seal, a 25-bit count and a 26-bit slot, and with it the
  record's statement that a render-backed accessibility id is the packed `RenderId`. ADR-0097 §2
  only for its list of permanent global state, which gains the seal table. ADR-0238 §4 only for
  the sentence on a handle's suffix (§4 here).
- The documents that teach the old rule are rewritten in the change that builds this one:
  "Slot generations" in `crates/flui-foundation/ARCHITECTURE.md` and the example of the crate's
  `README.md`; "Render-tree storage uses a `NodeSlab`" in `crates/flui-rendering/ARCHITECTURE.md`;
  the handle's documentation in `crates/flui-protocol/src/tree.rs` and the link's in
  `crates/flui-foundation/src/inspect/tree.rs` and `link_text.rs`; in `docs/agents/rust.md` the
  "A new identity" row of "Current forms" (a sealed domain's ledger is `SealedGenSlots`, not
  `GenSlots` with an owner check beside the id), the "ID offset" paragraph and the
  "No process-global state" rule, which `docs/crates.md` states too; a `docs/gaps.md` entry for
  the element tree; a `changelog.d` fragment.
- Four records say that a run numbers its elements from the start (ADR-0502, ADR-0421,
  `crates/flui-cli/README.md`, `crates/flui-driver/ARCHITECTURE.md`). They stay true: a new
  process starts every floor at 0.

## Pros and cons of the options

### 1. A seal above the count, in bits the slot half does not use

- Good, because the check is the compare every resolve makes: 0 bytes per id, node and slot,
  one XOR, 32 bytes per owner.
- Good, because the answer is exact for live owners and, through the floor, for owners that
  came and went on one seal.
- Good, because a slot carries 64 times the ids of option 2 and a table 64 times the counts.
- Good, because the nearest published design packs a recycled owner tag into the key the same
  way: sharded-slab takes thread ids from a free list, bounds them at 4 096 and builds its key
  of generation, thread id and index (`hawkw/sharded-slab@ed6e8230 src/tid.rs:32-35`,
  `:148-155`, `:186-192`, `src/cfg.rs:140`, `src/lib.rs:460`). Its recorded weakness is that the
  generation wraps (`src/lib.rs:159-163`), which the floor and the close remove here. salsa
  guards a cached index with a `Nonce` of its database packed as `(nonce << 32) | index` and
  falls back to a lookup on a mismatch (`salsa-rs/salsa@f7cb8dcb src/nonce.rs:15-44`,
  `src/ingredient_cache.rs:208-220`, `:238-239`); its ids carry no nonce.
- Bad, because the key of a sealed domain has a layout of its own, the slot's range shrinks by
  six bits, and a process-wide table appears.
- Bad, because names that leave the process need the two functions of §4.

Three forms of this option were weighed and left out. A slot that outruns its seal could take a
second seal, so no slot closes; it spends the seals that bound the number of owners to save
under 300 bytes per 33 554 431 recycles. A pool per thread needs no atomics; it loses seals with
its thread (§3). A name counted from the lease's floor would read `e12` in every arena; each
seam that makes a name would then hold a copy of a floor, where `name` is a function of the id.

### 2. A seal inside the 31-bit generation word

- Good, because the resolve is not edited: the ledger stores the whole word and the existing
  compare of `Generation` refuses a foreign id.
- Good, because every table that stores a `Generation` is closed with it, the local inbox among
  them, and `GenId` keeps one layout.
- Bad, because the count is 19 bits. A lease guarantees a slot 262 144 ids, 36 minutes of one
  recycle a frame at 120 Hz, after which the owner's seal is spent at its drop.
- Bad, because a table then gives 1.07 × 10⁹ counts, 103 days of one owner at that rate: a
  process that replaces such a presentation every hour spends a seal each time and is refused
  for good after 4 095 hours, about 170 days.
- Bad, because the element tree cannot take the form: its close is a panic, and 262 144
  recycles of one slot are within a session.

### 3. The documents state what the code does

- Good, because it needs no code, no API change and no run-time cost.
- Bad, because a mixed-up id marks, queries or edits a node of the wrong presentation and
  nothing reports it; an application with two windows holds two owners on one thread, so the
  mix-up is one wrong variable away. slotmap, whose keys have this layout, calls the case "safe,
  but unspecified, and can not be detected at runtime, so it can lead to a hard to find bug"
  (`orlp/slotmap@2d56154b src/lib.rs:162-164`), and Bevy's `Entity` names no world
  (`bevyengine/bevy@a0577b5c crates/bevy_ecs/src/entity/mod.rs:424-432`).
- Bad, because the relocation token already treats owner identity as worth a check, so the crate
  would hold two rules.

### 4. A wider id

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

### 5. Capabilities only

- Good, because a capability handed to a node at `attach` is bound to its owner by construction.
- Bad, because it closes two methods of 52: the marks, queries, edits and relocations still take
  a bare id, and the owner-local mint has to stay for `flui-view` and `flui-runtime`.
- Bad, because it removes public API to protect the one path that already cannot cross owners:
  a minted handle sends on its own owner's channel.

### 6. A random or per-owner first generation

- Good, because it costs nothing per id or resolve.
- Bad, because two bases `x` and `x + k` meet after `k` recycles of one slot: the check is right
  with a probability, beside a ledger whose rule is that no id is minted twice.
- Bad, because every test that names a generation becomes nondeterministic.

### 7. A lifetime brand

- Good, because a foreign id is a compile error and the check costs nothing at run time
  (Yanovski, Dang, Jung and Dreyer, "GhostCell: Separating Permissions from Data in Rust",
  ICFP 2021).
- Bad, because the brand is lexical: `LCellOwner::scope` and `generativity::make_guard!` (1.2.1)
  bind the owner inside a closure or a block, and `TCell` allows one owner per marker type
  (`uazu/qcell@a37533f6 src/lib.rs:212-226`). FLUI creates an owner per window at run time and
  keeps its ids in elements, queues, `'static` handles and other threads, so the brand would be
  erased at every one of those and the check would be a run-time one again.

### 8. Process-unique ids that are not slot indexes

- Good, because every id is unique in the process with no seal and no bound on owners. Masonry's
  `WidgetId` is a `NonZeroU64` from one `AtomicU64`
  (`linebender/xilem@ca9a62e3 masonry_core/src/core/widget.rs:42`, `:670-671`).
- Bad, because a resolve becomes a hash lookup where it is an index and a compare, on the path
  the render-scaling budgets count, and every slot-indexed side table (`SlotSet`, the local
  inbox, the learned reaches) loses its index.

## More information

- The defect report: <https://github.com/vanyastaff/flui/issues/1076>. Its acceptance tests are
  rows of `a_render_id_of_another_owner_resolves_nowhere`.
- Questions for the owner. The layout: 12 / 25 / 26 is chosen on the argument of §1; option 2
  is right instead if an unedited resolve and one layout of `GenId` are worth more than 64
  times the counts, and another row of §1's table if the bound of 4 095 owners or of 2²⁶ slots
  should move. The slot bound: it is a panic here, as the bound of 2³² is today, and becomes a
  typed refusal if `insert` should carry one to its callers. The plugin image: its table is its
  own until an entry point carries the host's (§3). The layout is three constants; changing it
  changes how ids read in the traces of a run and nothing else.
- Revisit when the element tree's record lands (the two ledgers should then share one form and
  one row of "Current forms"), when a process needs more than 4 095 render owners at once, when
  the perf scenarios show the resolve past ADR-0396 §3's bound, when a plugin entry point can
  carry a table, when AccessKit's `NodeId` widens, or when a second mint of `UiRuntimeId`
  appears.
- Crate versions read for this record: sharded-slab 0.1.7 (the version `Cargo.lock` pins), salsa
  0.29.0, slotmap 1.1.1 (the same), criterion 0.8.2 (the same), qcell 0.5.5, generativity 1.2.1,
  bevy 0.20.1, accesskit 0.25.2 (the same).
