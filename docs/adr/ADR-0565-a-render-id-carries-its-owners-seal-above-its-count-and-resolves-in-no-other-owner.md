# ADR-0565: A render id carries its owner's seal above its count and resolves in no other owner

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-27
- **Revised:** 2027-01-01: the local inbox keeps six mark bits, with the rerun mark of a layout
  that asks for itself; `NodeSlab` stores each slot's occupant as a 4-byte `Option<Count>` and
  resolves through `SealedGenSlots::holds`
- **Supersedes:** [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) §2 only
  (`GenSlots` as the one ledger, and a slot's first and last value: a sealed arena keeps a
  `SealedGenSlots`, mints from its lease's floor and closes a slot at `Count::LAST`), §3 only for
  the row of the render tree's slab (it holds a `SealedGenSlots` and a resolve compares seal and
  count), and §1 only for the upper half of a sealed key, which is a seal and a `Count`, not a
  `Generation`
- **Supersedes:** [ADR-0252](ADR-0252-layout-walk-leases-nodes-on-demand.md) item 1 of its
  decision only, its `GenSlots` ledger and the generation the ledger and the header hold, with
  the lines of "Slots and lease" that repeat them and the generation check item 3 names (the
  ledger is a `SealedGenSlots` that holds a slot's count, and the header holds the occupant's
  count)
- **Supersedes:** [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md)
  §1 only for a sealed key (63 bits are a seal, a 25-bit `Count` and a 26-bit slot), the
  context's sentence that a render-backed `AccessibilityNodeId` is the packed `RenderId` (it is
  the packed `SlotName`), and §2 only for "and `RenderId::from_u64` refuses a synthetic value"
  (a `RenderId` has no `from_u64`; `SlotName::from_u64` refuses one)
- **Supersedes:** [ADR-0204](ADR-0204-synthetic-semantics-nodes.md) only for the context's
  sentence that an `AccessibilityNodeId` is a packed `RenderId` (a render-backed one is the
  packed `SlotName` of the render object)
- **Supersedes:** [ADR-0097](ADR-0097-no-process-global-state-gate.md) §2's list of permanent
  global state only (it gains the seal table of a sealed id domain)
- **Supersedes:** [ADR-0238](ADR-0238-flui-driver-protocol.md) §4 only for the sentence on a
  handle's suffix (the suffix is the element's count, where that is not 1)
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §3 only for "`PipelineOwner::new` and `new_with_capacity` take the handle" (`try_new` and
  `try_new_with_capacity` take it, and the two named there exist in a testing build)
- **Related:** [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (the `GenSlots`
  ledger; its §2 ledger, base and close and the render row of §3 are restated here for a sealed
  arena),
  [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) (a
  packed key reserves its top bit; §1's layout and §2's clause on `RenderId::from_u64` are
  restated here for a sealed key),
  [ADR-0252](ADR-0252-layout-walk-leases-nodes-on-demand.md) (item 1 of its decision says the
  slab's ledger and its headers hold a slot's generation, which §2 here restates),
  [ADR-0204](ADR-0204-synthetic-semantics-nodes.md) (its context calls a render-backed
  accessibility id a packed `RenderId`, which §4 here restates),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (process-global state; §3 here asks for one
  static per sealed domain), [ADR-0238](ADR-0238-flui-driver-protocol.md) (§4's handle text, whose
  suffix §4 here restates),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (§3 names the constructors that take the text context, which §3 here renames),
  [ADR-0190](ADR-0190-owner-local-render-invalidation.md) (the two by-id mints of an invalidation
  capability),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (a `RenderId` is a plain value that crosses threads),
  [ADR-0311](ADR-0311-development-reload-is-a-hook-the-application-installs.md) (a scene plugin
  is an image of its own, which §3 here meets),
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (§3's bound on instructions is the bar of the resolve)
- **Sources:** the workspace on main `7215efd39` (2026-12-27), and its slab at `023964082`;
  `hawkw/sharded-slab@ed6e8230`
  (0.1.7), `salsa-rs/salsa@f7cb8dcb` (0.29.0), `zed-industries/gpui@ae352876`,
  `bevyengine/bevy@a0577b5c` (0.20.1), `linebender/xilem@ca9a62e3`, `orlp/slotmap@2d56154b`
  (1.1.1), `criterion-rs/criterion.rs@7f0d7455` (0.8.2), `uazu/qcell@a37533f6` (0.5.5),
  `CAD97/generativity@1667c683` (1.2.1), cited inline

## Context and problem statement

A `RenderId` is `(generation << 32) | slot` in a `NonZeroU64`
(`crates/flui-foundation/src/id.rs:714-724`). Every render tree mints from slot 0 and
`Generation::FIRST` (`crates/flui-foundation/src/generation.rs:152-156`), so two `PipelineOwner`s
of one process hold equal ids for different nodes. A resolve is one load and one compare of the
generation, `occupied && generations.generation(id.index()) == Some(id.generation())`
(`crates/flui-rendering/src/storage/node_slab.rs:92-94`), and it accepts the other owner's id.
Since `023964082` the slots stand in pages and the compare reads the slot's header,
`occupant == Some(id.generation())` (`storage/node_slab.rs:86-89`), which accepts it the same way.

| Fact | Evidence at `7215efd39` |
|---|---|
| Four doc comments promise that a foreign id is refused | `crates/flui-rendering/src/pipeline/owner/invalidation.rs:43`, `:60`; `owner/query.rs:42`, `:142` |
| `render_invalidation_handle` checks the slot and its attachment epoch only, and every node's epoch starts at `AttachmentEpoch::FIRST` | `owner/invalidation.rs:46-56`; `crates/flui-rendering/src/storage/entry.rs:64` |
| 52 public methods under `pipeline/owner.rs` and `pipeline/owner/` name a `RenderId` in their signature: 42 of `PipelineOwner`, 7 of `PipelineCell`, 2 of `RenderChildrenEdit`, 1 of `FramePass`. 50 take one id or more; `copy_pending_lazy_hosts` and `note_layout_marks` fill a collection the caller hands in. The slab has one resolve, which `get`, `get_mut`, `remove`, the header reads and the layout lease share | `rg` over the two paths; `pipeline/owner.rs:486`, `owner/cell.rs:593`; `storage/node_slab.rs:92-94`, `:151-183`, `:358-370` |
| Three of the 50 keep an id past the call and resolve nothing first. `with_teardown` puts its members into a `SlotSet`, which replaces a member of the same slot and another word. `set_root_id` writes the root slot, which six passes compare by equality. `with_batched_removals` writes the open batch's parent | `owner/cell.rs:474-500`, `owner/teardown.rs:49-58`, `crates/flui-foundation/src/slot_table.rs:263-296`; `owner/layout_inputs.rs:97-116`, `owner/layout.rs:236`, `:408`, `:419`, `owner/paint.rs:234`, `owner/hit_test.rs:86`, `owner/popups.rs:45`; `owner/cell.rs:445-451`, `owner/tree_edit.rs:271-275` |
| The by-id mint of the cross-thread handle has no caller outside tests; the owner-local mint has two | `crates/flui-view/src/element/sliver_adaptor.rs:746`, `crates/flui-runtime/src/renderer_binding.rs:56` |
| Files of 13 crates, one package and the facade name `RenderId`; a node holds two child ids inline in 24 bytes | `rg`; `crates/flui-rendering/src/storage/links.rs:14-17` |
| A `RenderNode` is at most 208 bytes, 216 where a debug build keeps its creation site; the slab refuses a slot past index 2³² − 1 with a panic | `render_node_slot_stays_within_its_budget`, `crates/flui-rendering/tests/layout_record.rs:11-19`; `storage/node_slab.rs:197-199` |
| The slab's free list is last-in first-out: an insert takes the slot the last removal left | `storage/node_slab.rs:187-195`, `:264-266` |
| The slab steps a slot at its release, by `peek` and `commit`. The insert of a listed slot reads the id through a shared reference and steps nothing, so the ledger's `mint_recycled` has no caller in the slab | `storage/node_slab.rs:251`, `:265`; `:186-195`, `:216`, `:97-103`; ADR-0313 §3, the row of the render tree's slab (`:115`) |
| The local inbox knows a slot's occupant by a 4-byte `Generation`, in an entry of 16 bytes that also holds an epoch, two flags and a byte of four mark bits | `crates/flui-rendering/src/pipeline/local_invalidation.rs:23-46`, `:56-63` |
| A render object's accessibility id, AccessKit `NodeId`, agent handle and inspector link are the same packed number, and the two texts spell the generation after a dot (`e12.3`, `r12.3`) | `crates/flui-semantics/src/identity.rs:48-56`, `crates/flui-semantics/src/agent.rs:849-857`, `crates/flui-protocol/src/tree/handle.rs:35-47`, `crates/flui-foundation/src/inspect/tree.rs:64-68` |
| A hit path's render ids are looked up in the published tree by that number, and a parsed inspector link builds a `RenderId` from its text and resolves it in the tree | `crates/flui-semantics/src/agent/actionability.rs:352`; `crates/flui-foundation/src/inspect/link_text.rs:57-67`; `crates/flui-runtime/src/ui_runtime/agent_inspect.rs:370-388`; `crates/flui-rendering/src/inspect.rs:111-127` |
| Three more paths hand a render id's packed word out as a `u64`: `as_u64`, which the trace fields of the frame path print; `TreeId::debug_value`, which has no caller; and the scene's pairing key, which only orders and compares it | `crates/flui-foundation/src/id.rs:790-795`, `:466-476`, `:868-873`; `crates/flui-rendering/src/pipeline/owner/layout.rs:186`; `crates/flui-layer/src/scene/footprint.rs:565-573`, `:834-878` |
| A marker is one open trait shared by the slab-index ids and the generational keys | `crates/flui-foundation/src/id.rs:182`, `:550-575`, `:714` |
| Relocation tokens and layout premises carry an allocation-identity seal the owner compares with `Rc::ptr_eq`; no test names `WrongOwner` | `owner/relocation.rs:14`, `:47`, `:578-579`, `:597-598`; `pipeline/owner.rs:89-92`; `owner/layout_inputs.rs:30-43` |
| The primary presentation's owner is built in `UiRuntime::construct` after the scheduler's wake hook is installed, a later one in `PresentationFactory::assemble`, whose refusal `assemble_presentation` answers with `unreachable!` and `prepare_presentation` with `UnknownRuntime` | `crates/flui-runtime/src/ui_runtime/construct.rs:160`, `:186`; `presentation/assembly.rs:129`; `ui_runtime/presentation_factory.rs:81-121`; `ui_runtime/presentations.rs:165-167`; `crates/flui-runtime/src/owner.rs:352-355` |
| A scene plugin is an image with a `PipelineOwner` of its own, which the host reaches through `flui_app_build(width, height)` alone and which the image never drops | `crates/flui-sdk/src/hooks/plugin_pipeline.rs:1-12`, `:119`; `crates/flui-hot-reload/ARCHITECTURE.md:79-88`; `crates/flui-hot-reload/src/plugin.rs:245-250`, `:337` |
| No CI job runs a bench: a pull request type-checks them and the full lane links them | `docs/testing.md`, "Benchmarks"; `.github/workflows/ci.yml:1021-1023` |
| An element slot at its last generation refuses its removal with a panic | `crates/flui-view/src/tree/element_tree.rs:194-203` |
| `UiRuntimeId` has one mint in a process | `crates/flui-runtime/src/runtime_services.rs:357-380` |

No code was built for this record: the costs below are read from these sources and computed.

The defect is not one method. A bare `RenderId` is accepted by every by-id entry of a second
owner, the mint of a capability among them, and the documents say the opposite. How does an owner
tell its own render id from another owner's, in every by-id method, without a byte per id and
without a second look at memory per resolve?

## Decision drivers

- The contract is already written: a stale, foreign or detached id has no capability and names
  no node. The code and the four comments must agree, in one place and not in 50 methods.
- An id is 64 bits. AccessKit's `NodeId` is `u64` and names a text run by a bare id
  (ADR-0320, drivers), and a wider id costs every child list, queue and side table of the frame
  path.
- The resolve is on every access of the frame path, under the render-scaling budgets. The fix
  adds no byte per id, node or slot, no branch, and no read beyond the slot header a resolve reads
  today and one word the walk reads once.
- The answer is exact. ADR-0313 holds that no id is minted twice for one slot; an owner check
  that is right with a probability is a weaker rule beside it.
- Owners are created at run time, one per presentation, and ids rest in elements, queues and
  `'static` handles and cross threads as plain values. A lexical brand cannot follow them.
- Exhaustion is a typed outcome or a closed slot, never a wrap (ADR-0313 §1), and a process that
  replaces its presentations for years does not meet it at the rate one presentation recycles a
  node: a kiosk, an Android process across activity recreations. The bound is stated in counts,
  which are exact, and in time at a named rate.
- What leaves the process keeps its form: an agent handle reads `e12`, an AccessKit id is the
  number a platform already holds, and the seal, which depends on the order owners were created
  in, is part of neither.
- A rule is a type first
  ([ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)):
  a number that holds a seal has no function that answers it, and state of the owner that keeps
  an id keeps one the tree resolved.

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

Chosen option: 1, because the compare a resolve makes then refuses a foreign id, in the 64 bits
the platform fixes and with an exact answer, and it gives a process 64 times the counts of
option 2 for one XOR per resolve. The three entries that keep an id past the call resolve it
first, and a type holds that (§2).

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
pub struct ArenaSeal(NonZeroU16);                    // 1..=4095: `Eq`, `Debug`, `Display`
pub struct Count(NonZeroU32);                        // 1..=33554431, checked as `Generation` is
impl Count {
    pub const FIRST: Self;
    pub const LAST: Self;
    pub const fn get(self) -> u32;
    pub const fn next(self) -> Option<Self>;         // None at LAST
}
impl TryFrom<NonZeroU32> for Count { type Error = CountPastItsWidth; }
pub struct SealedCount(NonZeroU64);                  // a seal and a count: `Copy`, `Eq`, `Debug`
pub struct TaggedSealedCount(NonZeroU64);            // a `SealedCount` and 16 bits of its table's
impl SealedCount { pub const fn tagged(self, tag: u16) -> TaggedSealedCount; }
impl TaggedSealedCount {
    pub const fn sealed_count(self) -> SealedCount;
    pub const fn tag(self) -> u16;
    pub const fn with_tag(self, tag: u16) -> Self;
}

// flui_foundation::id
pub trait Marker: 'static + Debug {}                 // as today, for every id
pub trait GenDomain: Marker { type Key: KeyForm; }   // the marker of a generational domain
pub trait KeyForm: form::Sealed { const SLOT_BITS: u32; }    // `form` is private
pub enum PlainKey {}                                 // 32 slot bits, a `Generation` above them
pub enum SealedKey {}                                // 26 slot bits, a count and a seal above
pub struct GenId<T: GenDomain>(/* NonZeroU64 */);

impl<T: GenDomain> GenId<T> { pub fn new(n: usize) -> Self; pub fn index(self) -> u32; }
impl<T: GenDomain<Key = PlainKey>> GenId<T> {        // as today
    pub fn new_gen(index: u32, generation: Generation) -> Self;
    pub fn generation(self) -> Generation;
    pub fn as_u64(self) -> u64;
    pub fn from_u64(packed: u64) -> Option<Self>;
}
impl<T: GenDomain<Key = SealedKey>> GenId<T> {
    pub fn seal(self) -> Option<ArenaSeal>;           // None for a fixture id
    pub fn sealed_count(self) -> SealedCount;         // what a table indexed by slot stores
    pub fn name(self) -> SlotName;                    // §4
    pub fn fixture(slot: u32, count: Count) -> Self;  // seal 0
}
```

- A plain key keeps the layout and the `Generation` of ADR-0320 §1, and nothing of an unsealed
  domain changes. `index` masks the form's `SLOT_BITS`.
- **A domain has one form, and there are two.** `GenDomain::Key` is one associated type, so a
  marker cannot be plain and sealed at once, and `KeyForm` has a private supertrait, so no
  crate writes a third form or a sealed key with 32 slot bits. Every generational marker of
  today names `PlainKey`, the three outside the crate included; `markers::Render` names
  `SealedKey`. A slab-index `Id<T>` asks for `Marker` alone, as today. What the two forms do
  differently in the shared code (the first key of `new`, `Debug`, `Display`,
  `TreeId::debug_value`) is the form's, behind the private supertrait.
- In a sealed key the seal and the count together tell one occupant of a slot from every other
  in the process, and `SealedCount` is that pair. A `Count` is 1-based and checked: it has no
  zero, `next` answers `None` at `LAST`, and a raw value enters through `TryFrom`, which is why
  ADR-0313 §1 made the generation a type.
- **No function answers an integer that holds a seal.** A sealed key has no `generation`: a
  count without its seal is a name (§4), not an identity, and a table that stored it would
  accept another owner's id. It has no `as_u64`, no `from_u64` and nothing in their place;
  `ArenaSeal` and `SealedCount` compare and print and give no number; and `TreeId::debug_value`
  of a sealed key is its name's packed value, the number a platform holds (§4). Inside the
  process the id is the key: `Hash`, `Eq` and `Ord` read the whole word, so the scene's pairing
  key holds the `RenderId` in an enum where it held a `u64`
  (`crates/flui-layer/src/scene/footprint.rs:565-573`), and a trace field prints the id. A
  table that keeps bits of its own beside a slot's occupant takes a `TaggedSealedCount`, whose
  37 and 16 bits fit its word. `Hash` hands the word to a hasher and `Display` prints its
  parts: a hasher written to keep the word and a parse of the text are the ways left, and no
  seam takes either by mistake.
- Seal 0 is never leased. `RenderId::new(n)` and `fixture` build seal 0, so they name no node of
  any render owner: a fixture id is stale in every tree. Both panic past the slot width, as
  `new` panics past 2³² today.
- `Debug` and `Display` stay two texts, as they are today (`id.rs:845-865`), and each prints
  the seal apart from the slot and the count. `Debug` of a sealed key is
  `GenId<Render>(index=0, seal=3, count=1)` where a plain key prints
  `GenId<Render>(index=0, generation=1)`. `Display` is `Render(0:1@3)`, the `slot:count` a
  plain key prints with the seal after an `@`. A fixture id prints seal 0. A trace field
  records the id through `Display`.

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

| Seal / count / slot | Live owners | Ids a slot carries, fresh seal | Guaranteed by a lease (§3) | First closed slot at 120 Hz, one recycle a frame | Counts a table gives before no seal is left (§3), and their time in one owner at 120 Hz, one recycle a frame | Slots of a tree |
|---|---|---|---|---|---|---|
| **12 / 25 / 26** | 4 095 | 33 554 431 | 4 194 304 | 77.7 h, 9.7 h on the worst lease | 1.20 × 10¹¹, 31.7 years | 2²⁶, 13.0 GiB of nodes |
| 12 / 19 / 32 (option 2) | 4 095 | 524 287 | 65 536 | 73 min, 9.1 min | 1.88 × 10⁹, 181 days | 2³², 832 GiB |
| 12 / 23 / 28 | 4 095 | 8 388 607 | 1 048 576 | 19.4 h, 2.4 h | 3.01 × 10¹⁰, 7.9 years | 2²⁸, 52.0 GiB |
| 12 / 27 / 24 | 4 095 | 134 217 727 | 16 777 216 | 12.9 days, 38.8 h | 4.81 × 10¹¹, 127 years | 2²⁴, 3.25 GiB |
| 10 / 27 / 26 | 1 023 | 134 217 727 | 16 777 216 | 12.9 days, 38.8 h | 1.20 × 10¹¹, 31.7 years | 2²⁶ |
| 14 / 23 / 26 | 16 383 | 8 388 607 | 1 048 576 | 19.4 h, 2.4 h | 1.20 × 10¹¹, 31.8 years | 2²⁶ |

The fourth and the sixth column are at §3's rule that a seal returned in the last eighth of its
counts is spent, in every row; "Pros and cons of the options" weighs that fraction. A day of one
slot recycled every frame at 120 Hz closes a third of a slot on a fresh seal. The sixth column
follows the slot width: the seal and the count share what the slot leaves. 24 bits of slot are
within the reach of a tree that is built and never drawn, and 28 leave a quarter of the counts
for a bound of 52.0 GiB of nodes.

Every time in this table and in §3 is at one recycle of one slot a frame; the counts are exact
at any rate. The slab's free list is last-in first-out, so a frame that inserts and removes `k`
nodes in turn recycles one slot `k` times and divides each time by `k`, and owners that recycle
at once divide the table's time by their number (§3). A lifetime takes one count more than its
releases (§3), so the times of the sixth column are for owners that live long against a frame:
owners replaced every `L` frames take `L / (L + 1)` of them, and half, the earliest at one recycle
and at most one replacement a frame, when replaced every frame.

No width of seal holds a fast bench: criterion keeps `ceil(iterations / 10)` inputs alive at
once for `BatchSize::SmallInput`
(`criterion-rs/criterion.rs@7f0d7455 src/lib.rs:242-244`, `src/bencher.rs:240-276`) and its
warm-up doubles the iterations until 3 s have passed, setup included (`src/routine.rs:279-304`,
`src/lib.rs:423`). A bench whose whole iteration, with setup and drop, takes 45.8 µs or less
therefore holds 6 554 owners in the round of 65 536 iterations, and 16 383 seals move that bound
to 11.4 µs. 19 benches in six files batch inputs that hold an owner. 17 of them, in four files,
name `BatchSize::SmallInput`
(`crates/flui-rendering/benches/{layout,paint,intrinsic_parent_data}.rs`,
`crates/flui-view/benches/scoped_build_drain.rs`); they bound their batch (Migration). The
other two name `BatchSize::PerIteration` already
(`crates/flui-view/benches/dense_update_reconcile.rs:188`,
`global_key_reparent_latency.rs:255`). No CI job runs a bench, so a later bench that keeps more
owners alive is found at its first run, by a panic that names the bound (§3).

### §2. `SealedGenSlots` stores the count, and one compare reads seal and count

```rust
// flui_foundation::generation
pub struct SealedGenSlots<T: SealedDomain> {
    /* the lease (§3), the seal in its place in a key, a count per slot */
}                                                         // not Clone, no Default, no Drop
impl<T: SealedDomain> SealedGenSlots<T> {
    pub fn lease() -> Result<Self, SealRefused>;                // from the domain's table (§3)
    #[cfg(any(test, feature = "testing"))]
    pub fn on(lease: SealLease<T>) -> Self;                     // from a test's own table
    pub fn mint_fresh(&mut self) -> Result<GenId<T>, SlotsExhausted>;  // a new slot at the
                                                                // leased floor + 1; writes
    pub fn holds(&self, occupant: Option<Count>, id: GenId<T>) -> bool; // an occupied header
                                                                // against the id's seal and count
    pub fn carries(&self, id: GenId<T>) -> bool;                // the id against the count
                                                                // this ledger stores
    pub fn count_of(&self, id: GenId<T>) -> u64;                // the id's count under this
                                                                // ledger's seal: above every
                                                                // count for another seal,
                                                                // never 0; reads no slot
    pub fn id_at(&self, slot: u32) -> Option<GenId<T>>;         // reads the slot's count
    pub fn peek(&self, slot: u32) -> Option<SealedRelease>;     // None at the last count
    pub fn commit(&mut self, release: SealedRelease);           // the step of a slot; writes;
                                                                // panics on a release this
                                                                // ledger's slot did not peek
    pub fn slot_count(&self) -> usize;
    pub fn named(&self, name: SlotName) -> Option<GenId<T>>;    // §4; reads
    #[cfg(any(test, feature = "testing"))]
    pub fn seed_count(&mut self, slot: u32, count: Count);      // writes; panics on a count
                                                                // at or below the leased floor
}
pub struct SlotsExhausted;                     // the next slot is past the key's slot width
pub struct SealedRelease {                     // not Copy, not Clone; fields private
    /* the slot, the `SealedCount` it was peeked at, the `Count` it steps to */
}

// flui-rendering::storage
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Held(RenderId);              // an id its tree resolved; a `SlotKey`
impl Held { pub(crate) fn id(self) -> RenderId; }
impl RenderTree { pub(crate) fn held(&self, id: RenderId) -> Option<Held>; }

// flui-rendering::pipeline: what the owner keeps of an argument
//   the root slot                 Option<Held>
//   the open removal batch        its parent is an Option<Held>
//   the open teardown             its members are a SlotSet<Held>
impl PipelineOwner {
    pub fn set_root_id(&mut self, id: Option<RenderId>) -> bool;   // whether the slot holds it
}
```

- `NodeSlab` holds a `SealedGenSlots<Render>` where it holds a `GenSlots`, and a slot's header
  holds its occupant's count as a 4-byte `Option<Count>`, `None` while the slot has no occupant.
  A resolve asks `ledger.holds(slot.occupant, id)`, which lowers `None` to 0 and compares
  `u64::from(count.get()) == ledger.count_of(id)`: integer
  against integer, so an empty header equals no id. `count_of` XORs the id's word with the
  ledger's seal in its place and shifts it down by `SEALED_SLOT_BITS`: the XOR clears the
  ledger's own seal and leaves a bit above the count for any other, a fixture's seal 0 among
  them, so the value is above every count, is never 0 and equals no header, vacant and retired
  slots included. An own id's value is its count, at least 1. `carries` is the same compare
  against the count the ledger stores, for an arena that keeps no header of its own. A
  `TreeLease` takes the seal word once beside the slots it lends, and each resolve of the walk
  makes one XOR with it. The other 47 entries gain no check, and the header and the ledger stay
  4 bytes per slot each.
- **One bookkeeping, two ledgers.** `GenSlots` and `SealedGenSlots` hold the same private
  per-slot counter, with its first value, its last, its peek and its commit; `GenSlots` is that
  counter from 1 to `Generation::LAST`, and the sealed ledger adds the lease and the seal. The
  close and the peek-then-commit rule of ADR-0313 §2 stay one implementation.
- **A sealed step commits only into the ledger that peeked it.** `GenSlots` keeps today's
  `Release` (`Copy`, its commit checked by a `debug_assert_eq!`,
  `crates/flui-foundation/src/generation.rs:116-121`, `:222-232`). The sealed ledger hands out
  a `SealedRelease` of its own, so a plain step does not compile into a sealed commit and a
  plain step's `to`, which can be past `Count::LAST`, never reaches a sealed slot: the sealed
  `to` is a `Count`, made by `Count::next`. A `SealedRelease` is neither `Copy` nor `Clone`
  and `commit` takes it by value, so one step commits once. Its `at` is the slot's
  `SealedCount`, seal included, and `commit` compares it with the slot's stored count under
  the ledger's own seal in every build and panics on a difference, naming a broken invariant
  as the commit's missing slot does today. A step peeked in another sealed ledger carries
  another seal (two live ledgers never share one, §3), and one kept from an earlier arena on
  the same seal carries a count at or below the floor the later arena was leased at, which no
  slot of that arena stores, so neither commits. The compare is one per removal, off the
  resolve path, and the slab, which peeks and commits in one `vacate`
  (`storage/node_slab.rs:251`, `:264-265`), moves its step into `commit` unchanged.
- **A slot's count is written by three calls, and each raises the floor.** `mint_fresh` writes
  a new slot's first count, `commit` writes the step of a release, and `seed_count` writes a
  test's count. The lease carries the floor its seal will return with (§3), and each of the
  three raises it to the count it wrote when that is higher. `id_at`, `carries`, `peek` and
  `named` read. The slab keeps the calls it makes today (ADR-0313 §3): `mint_fresh` for a new
  slot, `peek` before a slot is emptied and `commit` after, and the insert of a listed slot
  reads its id through `id_at` and writes nothing. The sealed ledger therefore has no
  `mint_recycled`: its one arena never calls it, and a second call that steps would count
  every recycle twice. A floor raised at a mint alone would miss the recycled id: an arena
  that inserts, removes and inserts again holds an id at the committed count, would return the
  count before it, and the next arena on the seal would mint that id again.
  `seed_count` refuses, with a panic, a count at or below the floor the lease was taken at,
  which an earlier arena may have minted. Slots it grows the ledger by carry the fresh first
  count, as `seed_generation` grows them at `Generation::FIRST`.
- A table that indexes by slot outside the slab stores what tells the occupant: the id, as
  `SlotIndex::find` compares (`crates/flui-foundation/src/slot_table.rs:73-76`), or the
  `SealedCount`. A table that only its owner's walk asks, with ids that walk resolved, may store the
  `Count` alone: the learned reaches keep a `Generation` since `c85178281`
  (`pipeline/owner/paint/reach.rs:466-470`), and keep the child's `Count` in its place, 4 bytes as
  now.
  The local inbox stores a `Generation` today
  (`pipeline/local_invalidation.rs:27`, `:44-46`): it stores a `TaggedSealedCount`, whose tag is
  its two flags and its six mark bits (the four phases, the sample mark of ADR-0521 and the rerun
  mark of a layout that asks for itself again), beside
  the epoch, and stays 16 bytes, which its `const` assertion holds (`:41`). A later table cannot
  store less by mistake, since a sealed key
  offers no count but as a name.
- **What the owner keeps of an argument is a `ResolvedId`.** `ResolvedId` has no constructor but
  `RenderTree::held`, which resolves, and one read, `id`. The three entries that keep an id
  past the call are typed by it, so none of them stores an id the tree does not hold:
  - `with_teardown`: a foreign or stale member is dropped at `begin_teardown` and evicts
    nothing, where a set of `RenderId` by slot would replace the member of its slot.
  - `set_root_id(Some(id))`: an id the tree does not hold leaves the root slot, the layout
    premise, `semantics_root_vacated` and the hit records' revision as they are, as a mark of a
    stale id leaves the queues, and the call answers `false`. It answers `true` when the slot
    holds what was asked, `None` included, as `set_render_children` answers whether it wrote
    (`owner/tree_edit.rs:40`). Without the resolve a foreign id would differ from the root
    where today it is equal, and the owner's real root would stop being laid out, painted and
    hit as the root. `root_id` answers `Option<RenderId>` as today, through `ResolvedId::id`.
  - `with_batched_removals(parent, f)`: a parent the tree does not hold opens no batch and `f`
    runs unbatched, as it does when a batch is open for another parent.

  A `ResolvedId` says the id resolved when it was taken, not that it still does: the root slot is
  cleared when its node is removed (`owner/tree_edit.rs:371-373`), and a batch and a teardown
  end with their call. **A question put to kept state resolves first, then asks.** A member of the
  open teardown is marked in its slot, which is cleared when its node leaves, so
  `teardown_takes(id)` (`NodeSlab::in_teardown_with_parent`) resolves the id and its parent and
  reads the two marks, and an id or a parent that no longer resolves is not taken: a parent that
  has left the tree removes nothing with it. An argument compared with the batch's parent or the root slot
  is resolved to a `ResolvedId` first (`begin_removal_batch`, `set_root_id`), and an id a walk or
  the tree's own links produced is compared through `ResolvedId::id`, as the six passes compare the
  root. No second way to make a `ResolvedId` exists for a query.

  The dirty lists and the paint queue are written by the scheduler's commits, which take the
  tree and resolve first (`pipeline/scheduler.rs:275-281`, `:390-397`), and
  `pending_lazy_hosts` is filled by the layout walk alone
  (`owner/layout.rs:631`) and asked by the full key (`pipeline/owner.rs:493-501`). The test of
  the Targets table holds a row for each of the 50. A method added later has no row until its
  author writes one, so the rule is one a reader holds (Migration): owner state that keeps an
  argument is a `ResolvedId`, and the method gets its row.
- **A fixture id that names an occupant is a test's mistake, and a testing build says so.**
  Under `cfg(any(test, feature = "testing"))` a resolve that misses on a seal-0 id whose slot
  is occupied at the id's count panics and names the fix: the test meant the node and holds an
  id the tree did not mint. Today such an id resolves, and tests name live nodes by it. Under
  a refusal alone, a test that asserts on the node fails, and one that asserts a refusal of
  another kind (the node is no box) passes for a reason its name does not give. A fixture id
  of a vacant slot or of another count is refused without a panic, which is what a test of an
  unknown id wants. The check reads the ledger through `named` and is in no shipped build. It
  is exact while the arena's floor is 0, which is every test under nextest, a process each.
- The step stays inside the seal: `peek` answers `None` at `Count::LAST` and the slab retires
  the slot, as it does today at `Generation::LAST` (ADR-0313 §2).
- `mint_fresh` refuses a slot past index 2²⁶ − 1 with `SlotsExhausted`, and the slab answers it
  with the panic it has today past index 2³² − 1 (`storage/node_slab.rs:197-199`), naming the
  bound.
- The floor is the highest count the ledger wrote for any slot, or the floor the lease was
  taken at when it wrote none. The lease holds it, the three writing calls raise it, and the
  lease's `Drop` returns it (§3): the ledger has no `Drop` of its own and no slot is read at
  the return. A slot released and not used again leaves a floor one above its last id, so a
  lifetime that releases its hottest slot `r` times takes `r + 1` counts of its seal. The slab
  declares its slots before its ledger, so a node's `Drop` runs while the seal is still
  leased.
- `GenSlots` keeps its surface, `mint_recycled` included, for an arena this record does not
  seal (§6). A sealed ledger is not `Clone`: a copy would be a second arena on one seal.
  `seed_count` is what `age_free_head` seeds a slot's last count with
  (`storage/node_slab.rs:312-319`). It raises the floor to `Count::LAST`, so the owner of such
  a test returns its seal spent (§3), one of the 4 095 its process has.

### §3. A seal is leased from a table and returns with a floor

```rust
// flui_foundation::generation
pub const SPENT_FLOOR: u32 = 7 << (COUNT_BITS - 3);  // 29 360 128: a seal returned with a
                                                     // floor at or above it is spent
pub struct SealPool<T: SealedDomain> {
    /* [AtomicU32; 1 << SEAL_BITS]: a floor and a leased bit per seal */
}
impl<T: SealedDomain> SealPool<T> {
    pub const fn new() -> Self;
    #[cfg(any(test, feature = "testing"))]
    pub fn lease(&'static self) -> Result<SealLease<T>, SealRefused>;
}
pub struct SealLease<T: SealedDomain> {
    /* the pool, the seal, the floor it was taken at, the floor it returns with */
}                                               // Send, not Clone; its Drop returns the seal
pub enum SealRefused {
    AllLeased,    // no seal is free and one is leased: an arena that drops may free one
    AllSpent,     // no seal is leased and none can be: nothing in this process frees one
}

// flui_foundation::id
pub trait SealedDomain: GenDomain<Key = SealedKey> {
    fn seals() -> &'static SealPool<Self>;      // the domain's one table in this image
}
static RENDER_SEALS: SealPool<markers::Render> = SealPool::new();
impl SealedDomain for markers::Render { fn seals() -> &'static SealPool<Self> { &RENDER_SEALS } }

// flui-rendering
impl RenderTree {
    pub fn try_new() -> Result<Self, SealRefused>;
    pub fn try_with_capacity(capacity: usize) -> Result<Self, SealRefused>;
}
impl PipelineOwner {
    pub fn try_new(text: TextContextHandle) -> Result<Self, SealRefused>;
    pub fn try_new_with_capacity(capacity: usize, text: TextContextHandle)
        -> Result<Self, SealRefused>;
}
#[cfg(any(test, feature = "testing"))]
impl PipelineOwner {
    pub fn try_new_in(text: TextContextHandle, seals: &'static SealPool<markers::Render>)
        -> Result<Self, SealRefused>;
    pub fn new(text: TextContextHandle) -> Self;         // new_in on the domain's table
    pub fn new_with_capacity(capacity: usize, text: TextContextHandle) -> Self;
    pub fn new_in(text: TextContextHandle, seals: &'static SealPool<markers::Render>) -> Self;
}
#[cfg(any(test, feature = "testing"))]
impl RenderTree {
    pub fn new() -> Self;
    pub fn with_capacity(capacity: usize) -> Self;
    pub(crate) fn try_new_in(seals: &'static SealPool<markers::Render>)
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

#[derive(Clone, Copy, Default)]
pub(crate) struct RenderOwners {                // where this runtime's owners lease
    #[cfg(test)]
    seals: Option<&'static SealPool<markers::Render>>,
}
impl RenderOwners {
    pub(crate) fn build(self, text: TextContextHandle) -> Result<PipelineOwner, SealRefused>;
}
impl RuntimeHostServices<'_> {
    #[cfg(test)]
    pub(crate) fn with_render_seals(self, seals: &'static SealPool<markers::Render>) -> Self;
}
```

- **Two live arenas never share a seal.** `lease` sets the seal's leased bit by compare-exchange
  and the lease clears it when it drops.
- **A later arena on a seal starts above the earlier one.** A lease is taken at its seal's
  floor and returns with the highest count its ledger wrote for a slot (§2), in the one store
  that clears the leased bit; a lease no ledger wrote through returns the floor it was taken
  at. The next lease mints from `floor + 1`. Equal ids therefore mean one arena, one slot and
  one count, with no probability in it.
- **A seal returned in the last eighth of its counts is spent.** A seal whose floor is at or
  above `SPENT_FLOOR`, 29 360 128, is never leased again. Without a threshold a late lease
  would close each slot at its first release. Every lease so gives each of its slots at least
  4 194 304 ids, 9.7 hours of one recycle a frame at 120 Hz, after which the slot closes for
  under 300 bytes (§1). The fraction is chosen on what each side costs: a closed slot costs
  its bytes, and a table with no seal left refuses every later owner for good ("Pros and cons
  of the options" has the other fractions).
- **What a table gives a process.** A lifetime that releases its hottest slot `r` times takes
  `r + 1` of its seal's counts, whatever its other slots did. One lifetime can spend its seal,
  so the number of lifetimes a table guarantees is 4 095. No seal is the last one before the
  lifetimes have together taken 4 095 × 29 360 128 counts, about 1.20 × 10¹¹. After that the
  table refuses for good (§7). An owner that lives on takes nothing more from the table than
  its one seal: the counts are spent by owners that are replaced. In time, at one recycle of
  one slot a frame at 120 Hz and at most one replacement a frame, a lifetime of `L` frames
  takes `L + 1` counts: the fresh mint of its lease writes `floor + 1` before any release. A
  seal so serves `68.0 h × L / (L + 1)` of that rate before it is spent: 68.0 hours for owners
  that live long against a frame and 34.0 hours, the earliest, for owners replaced every
  frame. For one owner at a time the table lasts 31.7 years, and 15.9 at the earliest; that
  time is divided by the number of owners that keep the rate at once and by the recycles a
  frame gives one slot. 100 such owners spend the table in 116 days when they live a minute
  or more, 115 days when replaced every second, 105 days every 10 frames and 58 days, the
  earliest, every frame. Replaced every 30 hours they take three lifetimes from a seal, the
  third of which crosses `Count::LAST`, and the table lasts 154 days.
- **The lowest floor is leased first, then the lowest seal.** The first 4 095 arenas of a table
  start at count 1, so the names of §4 read as they do today.
- **The table is its domain's.** A sealed ledger is made by `SealedGenSlots::lease`, which
  asks `T::seals()`, and `markers::Render` and its table are declared together in
  `flui-foundation`, beside the key counter the crate already keeps
  (`crates/flui-foundation/src/key.rs:43`). The orphan rule leaves `Render` that one `seals`.
- **A second table is a test's.** `SealPool::lease`, `SealedGenSlots::on`, `try_new_in` and
  `new_in` exist under `cfg(any(test, feature = "testing"))`, and the runtime's
  `with_render_seals` under `cfg(test)` of `flui-runtime` alone. Two tables in one image mint
  equal ids, and a shipped image has no function that leases from a second: "equal ids mean
  one arena" holds there by what compiles and not by a rule on statics. A test's table is a
  `static` declared inside the test function, so no two tests share one: a table outlives its
  test, and a test that fills a shared one refuses its neighbour.
- **The table is its image's.** `RENDER_SEALS` is a `static`, and every image that links
  `flui-foundation` has its own copy, the cost ADR-0097 names for any static. Inside
  one image a seal is unique across threads, as a `Send` id needs: a pool kept per thread loses
  its returned seals when the thread ends, and a test binary that runs each test on a thread of
  its own would spend 4 095 seals in 4 095 tests. A scene plugin is a second image, so its
  owner can hold a seal a host owner holds. The two meet in no by-id method: the host calls
  `flui_app_build(width, height)`, which carries no id in, and what comes back is a `Scene`,
  whose chunk owners the engine compares inside that scene's content
  (`crates/flui-engine/src/record/cache.rs:474-481`,
  `crates/flui-layer/src/scene/footprint.rs:571`) and resolves in no owner.
- **A host's table does not reach a plugin image.** An entry point that carried it would be a
  later record's, and that record has a leak to close first: a plugin image never drops its
  pipeline (`crates/flui-hot-reload/src/plugin.rs:245-250`), so a lease it took from the
  host's table would not return, and 4 095 reloads would leave the host no seal.
- **No lock and no allocation.** A lease is one pass over 4 095 atomics and one
  compare-exchange, and a return is one store. The table is 16 KiB of zeroed static data per
  sealed domain.
- **A refusal says which kind.** A pass that finds no free seal below `SPENT_FLOOR` answers
  `AllLeased` when it read a leased bit and `AllSpent` when it read none. `AllSpent` is exact:
  a spent seal never changes. `AllLeased` is what a pass read, and under leases and returns on
  other threads a seal can come free behind it; on one thread it is exact, and a caller may
  ask again after an owner drops.
- `RENDER_SEALS` is process-global state that is neither immutable data nor a monotonic
  counter, the two shapes ADR-0097 §2 exempts, so that section has to list it: permanent state,
  the seal table of a sealed id domain, as ADR-0419 §3 listed `OWNER_VALUES`.
- **No constructor panics outside tests.** `RenderTree` loses `Default`.
  `PipelineOwner::new`, `new_with_capacity`, `new_in`, `RenderTree::new` and `with_capacity`
  exist under `cfg(any(test, feature = "testing"))` alone, for the 262 and 16 call sites of
  `PipelineOwner::new(` and `RenderTree::new(` in tests, benches and the two kits
  (`crates/flui-rendering/src/testing/harness.rs:187`,
  `crates/flui-view/src/testing/lazy_page.rs:77`), where `docs/PANIC-POLICY.md` lets a panic
  be the report. The three production calls of the first and the one of the second
  (`presentation/assembly.rs:129`, `renderer_binding.rs:153`, `plugin_pipeline.rs:119`;
  `owner/construction.rs:54`) and the eight doc examples use the `try_` form. `new` is
  `new_in` on `markers::Render::seals()`, and every testing constructor panics through one
  private function, so `new_in` on a test's own table shows the message `new` gives. The
  message names the refusal, the bound of 4 095 live owners and its usual cause, a batch of
  bench inputs that each hold an owner, with the batch sizes that respect it
  (`BatchSize::NumIterations`, `PerIteration`): no CI job runs a bench, so that message at a
  bench's first run is what tells its author.
- **The runtime passes the refusal on, typed.** `PresentationState::new` takes the built
  owner and leases nothing. `UiRuntime::construct` builds the owner before it installs the
  scheduler's wake hook (`construct.rs:160`) and answers `UiRuntimeError::RenderOwners`.
  `PresentationFactory::assemble` builds it before it mints the presentation's identity and
  answers `RefusedAssembly` with the untouched window; what it refuses today is the reason
  `RuntimeRetired`. `assemble_presentation` returns that `Result` in place of its
  `unreachable!`, and `prepare_presentation` maps `RenderOwners` to
  `PublicationError::RenderOwners` and `RuntimeRetired` to `UnknownRuntime` as today.
- **Every owner of a runtime is built by one value.** `RuntimeHostServices` holds a
  `RenderOwners` and `RuntimeServices` carries it to `construct`, which builds the primary
  presentation's owner with its `build` and keeps the value in the `UiRuntime`.
  `UiRuntime::presentation_factory` (`ui_runtime/presentation_factory.rs:43`) copies it into
  each `PresentationFactory`, whose `assemble` builds a later owner with it. In a shipped
  build `RenderOwners` has no field and `build` is `PipelineOwner::try_new`.
  In the crate's own lib tests, whose dev-dependencies turn `flui-rendering/testing` on
  (`crates/flui-runtime/Cargo.toml:134`), it holds an optional table that
  `with_render_seals` sets, and `build` is then `try_new_in`. A test calls
  `UiRuntime::construct` on such services, as `for_test_on` does (`construct.rs:334-360`).
  The crate's `testing` feature is not widened and no other crate reaches the seam.
  `RenderingBinding::new` (`crates/flui-runtime/src/renderer_binding.rs:152-154`) and
  `PluginPipeline::mount` (`crates/flui-sdk/src/hooks/plugin_pipeline.rs:103-120`) return
  `Result<Self, SealRefused>`, and the entry `app_plugin!` generates answers null for it, a
  skipped frame, and mounts again at the next build.

### §4. Outside its owner a render object is named by its slot and count

```rust
// flui_foundation::generation
pub struct SlotName { /* slot: u32, count: Count */ }   // as_u64() == (count << 32) | slot
impl SlotName {
    pub const fn new(slot: u32, count: Count) -> Option<Self>;  // None past the slot width
    pub const fn slot(self) -> u32;
    pub const fn count(self) -> Count;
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
- **The split is in the types.** A `RenderId` gives no integer but its slot and its name, and
  the one id built from integers is a fixture, whose seal 0 resolves nowhere (§1), so each seam
  goes through `name` one way and `render_id_named` the other, or does not compile: the hit
  path's lookup (`agent/actionability.rs:352`), `element_id_of`,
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
- **On a seal's later lease every handle of the tree carries a suffix.** An arena leased at
  floor `F` mints each fresh slot at `F + 1`, so past the 4 095th arena of a table a first
  occupant reads `e12.58`, not `e12`, and every text and AccessKit number of that window
  differs from the ones a first arena gives. ADR-0238 §4 rests on handles "as short as
  the tree is small": that holds for the first 4 095 arenas of a process, and each later handle
  is longer by a dot and at most 8 digits. A handle is opaque to its client, and a new process
  starts every floor at 0, so a run still numbers its elements from the start. One test that
  builds more than 4 095 owners in a process and asserts a handle's text fails at the 4 096th.
  Under this record the sentence of ADR-0238 §4 on the suffix reads: the suffix is the
  element's count, where that is not 1.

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
  removal with a panic where the render slab retires a slot, and a slot carries 33 554 431
  counts on a fresh seal and 4 194 304 on the latest lease where the tree has 2³¹ − 1 today, so
  its record first decides whether that close retires, and with it which spent fraction its
  table takes. Until then it keeps `GenSlots`, and `docs/gaps.md` names the open defect.
- **`UiRuntimeId`, never.** One counter mints every runtime incarnation of the process, so
  there is no second arena for an id to be foreign to. A second mint would reopen this.
- The signal graph, the synthetic semantics source, the scene's node slots and the engine's slot
  mint keep `GenSlots`. This record did not read their by-key entries for the same defect. A
  scene link already carries its lineage (`crates/flui-foundation/src/inspect/tree.rs:20-29`),
  and ADR-0320 records that two semantics sources mint equal values and rests on owner admission.

### §7. Failure paths

- **No seal is free.** `SealedGenSlots::lease` answers `AllLeased` or `AllSpent`, nothing is
  leased, and `try_new` returns it before any other state exists. The runtime carries it to
  `UiRuntimeError::RenderOwners`, `RefusedAssembly` and `PublicationError::RenderOwners` (§3).
- **Every seal is spent.** The refusal is `AllSpent` for the rest of the process and nothing
  frees a seal: the owners that live go on, and no new one is created. It is reached after
  4 095 lifetimes at the earliest, each of which released one slot 29 360 127 times or more.
- **A slot reaches its seal's last count:** its removal retires it and every id of it keeps
  refusing. The owner's seal is then spent at its drop.
- **A slot is released and inserted again before its owner drops:** the id of the second
  occupant carries the committed count, and the seal returns with that count as its floor
  (§2), so the next arena on the seal mints above it.
- **A tree reaches 2²⁶ slots:** the insert panics and names the bound. No frame is drawn of
  such a tree (§1).
- **An id the tree does not hold, given to an entry that keeps one:** nothing is kept. The
  teardown drops the member, the root slot stays and `set_root_id` answers `false`, the batch
  does not open (§2).
- **A fixture id that names an occupied slot and its count:** refused, and in a testing build
  a panic that names the fix (§2).
- **More live owners than seals in a test or a bench:** the testing constructor panics and
  names the bound (§3).
- **A step committed into a ledger that did not peek it, or committed against a slot that
  moved since:** `commit` panics before it writes, in every build, and the slot keeps its
  count (§2). A plain `Release` does not compile there, and a second commit of one step does
  not compile.
- **A panic.** `lease`, the sealed step and the lease's `Drop` run no user code and hold no
  lock, so there is nothing to re-enter and no state to leave half-written. A caught panic
  between `peek` and `commit` steps nothing, as before. A node whose `Drop` creates an owner
  gets another seal, since its own is still leased.
- **A leaked owner** (`mem::forget`) keeps its seal leased for the life of the process: one seal
  lost and no id reused.
- **A lost race for a seal** scans again; each loss is another thread's lease, so the loop ends.
- **Arithmetic.** `SEAL_BITS + COUNT_BITS + SEALED_SLOT_BITS == 63` is a `const` assertion, a
  key is built in `u64` below `DOMAIN_BIT`, and the last key is seal 4 095 at count 33 554 431
  and slot 67 108 863. A `Count` steps through `next`, which answers `None` at `LAST`, and a
  raw count enters through `TryFrom`. A floor is at most 33 554 431 and fits its entry beside
  the leased bit. `0 < SPENT_FLOOR` and `SPENT_FLOOR <= Count::LAST.get()` are a `const`
  assertion, so a lease always has a count to mint: `floor + 1` is at most `SPENT_FLOOR`. A
  name's packed value keeps its count below bit 57, so it sets no `DOMAIN_BIT`. A
  `TaggedSealedCount` is 37 and 16 bits of 64, non-zero because a count is.

### Targets

| Target | Bar | Held by |
|---|---|---|
| An id of another live owner | names no node, mints no capability, enters no set and leaves the root slot and the open batch as they are, in each of the 50 public methods that take an id; `set_root_id` answers `false` | `a_render_id_of_another_owner_resolves_nowhere` |
| An id of a dropped owner whose seal the receiver took, the id of a slot that owner removed and filled again among them | the same, and no id the receiver mints equals one of them | `an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it` |
| The floor a seal returns with | the highest count written for a slot: by a fresh mint, by the commit of a release with no insert after it, by a seed; the floor it was taken at when nothing was written | `a_seal_returns_with_the_highest_count_written_for_a_slot` |
| A sealed step | commits only into the ledger and the slot count that peeked it, once; a step of another ledger panics before it writes, in every build | `a_step_peeked_in_one_sealed_ledger_does_not_commit_into_another`; `tests/ui/a_sealed_release_commits_once.rs`, `tests/ui/a_plain_release_does_not_commit_into_a_sealed_ledger.rs` |
| Bytes per id, per child list, per node, per inbox entry | 8, 24, 0 added, 16 | the `const` assertions: `size_of::<RenderId>() == 8`, new beside `id.rs:875-879`; `links.rs:16-17`; `local_invalidation.rs:41`; and `render_node_slot_stays_within_its_budget` |
| Work per resolve | one XOR with the ledger's seal word more: every counter of the scenarios equal, `instructions` inside the 3% ADR-0396 §3 allows, no baseline file in the diff | `perf_the_first_frame_of_1000_rows`, the three `perf_scaling_*` scenarios of `crates/flui-rendering/tests/perf.rs`, under `perf.yml` |
| A lease and its return | no allocation | `a_seal_lease_asks_nothing_of_the_heap` |
| Live owners on one table | 4 095, the next refused `AllLeased` | `the_lease_after_the_last_seal_is_refused_as_all_leased` |
| Ids a slot carries in any lease | at least 4 194 304: a seal returned at floor `SPENT_FLOOR − 1` is leased again and mints at `SPENT_FLOOR`, and one returned at `SPENT_FLOOR` is not | `a_seal_returned_at_its_spent_floor_is_never_leased_again` |
| A table whose every seal is spent | refuses `AllSpent` | `a_table_of_spent_seals_refuses_as_all_spent` |
| Names outside the owner | `e12`, `r12` and the AccessKit number unchanged at floor 0, equal for two owners' nodes at one slot and count | `a_render_object_is_named_outside_its_owner_by_slot_and_count` |
| Names on a returned seal | the name of a first occupant at floor `F` has count `F + 1`, and it resolves back to the node | `a_first_occupant_on_a_returned_seal_is_named_with_its_count` |
| An integer that holds a seal | `as_u64`, `from_u64`, `generation` and `new_gen` do not compile on a `RenderId`, nor does a conversion of an `ArenaSeal` or a `SealedCount` to an integer (`u64::from`, `as`) | `tests/ui/a_sealed_id_has_no_packed_value.rs` |
| The form of a key | one of two per domain, and no third outside `flui-foundation` | `tests/ui/a_key_form_is_not_implemented_outside_its_crate.rs` |
| A fixture id that names an occupied slot and its count, in a testing build | a panic that names the fix; a fixture id of a vacant slot is refused without one | `a_fixture_id_that_names_an_occupant_panics_in_a_testing_build` |
| An id of another seal, or a fixture id, at a vacant or a retired slot | names no node and writes no header: `set_parent` and `set_index_in_parent` leave the slot as it was, and the next occupant has no parent | `an_id_of_another_seal_resolves_at_no_empty_slot` |
| More than 4 095 live owners in a test or a bench | the testing constructor's panic names the refusal, the bound (`4095`) and the batch sizes that respect it (`BatchSize::NumIterations`, `BatchSize::PerIteration`) | `the_testing_constructor_names_the_owner_bound_when_no_seal_is_free`, through `new_in` on the test's own table |
| The text of a sealed id | `Debug` is `GenId<Render>(index=0, seal=3, count=1)` and `Display` is `Render(0:1@3)` | `a_sealed_id_prints_its_seal_apart_from_its_slot_and_count` |
| Binary size | within the `size` job's limits; the table adds zeroed data only | CI's `size` job |

### Consequences

- Good, because the four comments become true with no edit, and a later by-id method of
  `PipelineOwner` that resolves is closed by the resolve it already makes.
- Good, because a fixture id resolves in no owner, which is what the fixtures that use one
  mean, and a testing build stops the test that meant a node.
- Good, because two windows' render ids differ in the logs and traces of a run.
- Good, because a number that holds a seal has no function to come from, so a seam written
  later cannot publish one.
- Good, because a slot carries 33 554 431 ids on a fresh seal and at least 4 194 304 in any
  lease, so the element tree can take the same form once its close is decided.
- Bad, because a process can lose the ability to create a render owner for good, once every
  seal of its table is spent (§3, §7): after 4 095 × 29 360 128 counts, 31.7 years of one
  long-lived owner at a time at one recycle a frame at 120 Hz, 116 days for 100 such owners
  at once, and at the earliest, for owners replaced every frame, half of each: 15.9 years and
  58 days.
- Bad, because a table holds at most 4 095 render owners at once, and a bench that keeps more
  alive is refused at its first run, by a panic and not by CI, which runs no bench.
- Bad, because a later by-id entry that keeps its id is closed only if its state is typed
  `ResolvedId`: the compiler holds the three of today, and a fourth is held by a rule a reader
  holds (Migration), since its row of the test exists only once its author writes it.
- Bad, because `set_root_id` answers a `bool` its callers did not have to read before, and an
  id the tree does not hold no longer vacates the root.
- Bad, because a render tree holds at most 2²⁶ slots where it held 2³², and the bound is a
  panic.
- Bad, because a render slot carries 33 554 431 ids where it carried 2³¹ − 1, so a slot can
  close in a session of days, and of hours on a seal's latest lease; the cost is its bytes.
- Bad, because a sealed key has its own layout: `Generation` is no part of a `RenderId`, a
  generational marker names its form, the local inbox repacks its entry, the scene's pairing
  key holds an id, and a resolve gains an XOR.
- Bad, because `flui-foundation` gains a static of 16 KiB that every image copies, so a plugin
  image's ids are not told from the host's (§3).
- Bad, because the packed `RenderId` and the accessibility id are no longer one number: code
  that converted between them by value goes through `name` and `render_id_named`.
- Bad, because past the 4 095th arena of a table every handle of a window carries a suffix
  that depends on what earlier arenas did, and is up to 9 characters longer (§4).
- Bad, because a testing build panics where a shipped build refuses, for a fixture id that
  names an occupant (§2).
- Neutral, because an id of an earlier process run is not told apart: seals start again at 1.

### Confirmation

- **The compiler.** `tests/ui` of `flui-foundation`: `a_sealed_ledger_cannot_be_cloned.rs`,
  `a_seal_lease_cannot_be_cloned.rs`, `a_sealed_release_commits_once.rs` (a second `commit`
  of one `SealedRelease` is a use after move),
  `a_plain_release_does_not_commit_into_a_sealed_ledger.rs`,
  `a_sealed_id_has_no_packed_value.rs` (no `as_u64`,
  `from_u64`, `generation` or `new_gen` on a `RenderId`, and no integer from an `ArenaSeal` or
  a `SealedCount`), `a_key_form_is_not_implemented_outside_its_crate.rs`. `tests/compile_fail`
  of `flui-rendering`: `default_render_tree.rs`, beside `default_pipeline.rs`. The `const`
  assertions of §7 and of the Targets table. `ResolvedId` has one constructor, and the root slot,
  the batch's parent and the teardown's members are typed by it. Outside a testing build a
  sealed ledger has one constructor, `lease`, and no function takes a table. The sealed
  ledger has no `mint_recycled`: a slot steps in `commit` alone.
- **CI.** The `size` job. `gh workflow run Perf --ref <branch>` with no baseline file in the
  diff.
- **Tests of `flui-foundation`** (`tests/generation.rs`, `tests/heap_counting.rs`,
  `tests/inspect.rs`), each on a table of its own, a `static` inside the test function:
  `two_sealed_ledgers_never_mint_one_key`.
  `a_later_ledger_on_one_seal_starts_above_every_count_of_the_earlier`: the first ledger
  mints a slot, steps it three times by `peek` and `commit` and reads `id_at` after each
  step, the way the slab recycles; it drops, and the second ledger on the seal, which the
  test gets by holding every other seal leased, mints a first id whose count is above each
  of the four the first one read.
  `a_seal_returns_with_the_highest_count_written_for_a_slot`: one case each for a ledger that
  only minted, one whose last write was a `commit` with no read after it, one that seeded a
  count, and a lease no ledger wrote through; the next lease's first count is that floor
  plus one.
  `a_seal_returned_at_its_spent_floor_is_never_leased_again`,
  `a_step_peeked_in_one_sealed_ledger_does_not_commit_into_another`: two ledgers on two
  seals, each with slot 0 at count 1; `b.commit(a.peek(0))` panics under `catch_unwind`, and
  `b.id_at(0)` is what it was. A second case keeps a step of a dropped ledger and commits it
  into the next ledger on the same seal, which the test gets by holding every other seal
  leased, with the same result.
  `a_seeded_count_at_or_below_the_leased_floor_is_refused`,
  `a_sealed_id_prints_its_seal_apart_from_its_slot_and_count`,
  `the_lowest_floor_is_leased_first_then_the_lowest_seal`,
  `a_sealed_slot_closes_at_its_seals_last_count`,
  `the_lease_after_the_last_seal_is_refused_as_all_leased`,
  `a_table_of_spent_seals_refuses_as_all_spent`, `a_leaked_ledger_keeps_its_seal_leased`,
  `leases_taken_on_many_threads_are_distinct`, `a_fixture_id_names_no_slot_of_a_sealed_ledger`,
  `a_ledger_refuses_the_slot_past_its_width`, `a_count_refuses_a_value_past_its_width`,
  `a_tagged_sealed_count_gives_back_its_count_and_its_tag`,
  `a_seal_lease_asks_nothing_of_the_heap`,
  `a_parsed_render_link_equals_the_link_that_printed_it`,
  `a_link_refuses_a_count_no_name_carries`.
- **Tests of `flui-rendering`.** `a_render_id_of_another_owner_resolves_nowhere`: two owners,
  `id_a.index() == id_b.index()`, `id_a != id_b`, and one row for each of the 50 public
  methods that take an id, called with the other owner's id of an occupied slot: both mints
  answer `None`, the marks and a drained request leave the receiver clean, a query answers
  `NodeNotFound`, `with_teardown(&[own, foreign], ..)` removes `own`, `set_root_id` answers
  `false` and leaves the receiver's root, which the next frame lays out and paints, and a
  removal inside `with_batched_removals(foreign, ..)` writes its parent's list at once.
  `an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it`, through `try_new_in`
  on a table whose other seals the test holds leased: the first owner inserts two nodes,
  removes one and inserts a third, which takes the freed slot, so it holds an id at a
  committed count; it drops, and the second owner fills the same slots. Each of the first
  owner's three ids is put to the 50 rows of the test above and refused in each, and none
  equals an id the second owner minted.
  `a_first_occupant_on_a_returned_seal_is_named_with_its_count`, on a table of its own set up
  the same way.
  The teardown's queries through `ResolvedId` are held by the five tests it has
  (`crates/flui-rendering/tests/subtree_removal.rs:429-544`), which stay as they are.
  `a_detached_batch_and_a_layout_premise_of_another_owner_are_refused`.
  `a_render_object_is_named_outside_its_owner_by_slot_and_count`.
  `a_fixture_id_that_names_an_occupant_panics_in_a_testing_build`.
  `an_id_of_another_seal_resolves_at_no_empty_slot`: an owner inserts two nodes, removes one,
  and drives a slot to `Count::LAST` with `seed_count` and removes it; an id of another owner,
  a fixture id and an id of the same slot at another count are each put to `get`,
  `set_parent`, `parent` and the lease's `acquire` at the vacant and at the retired slot, and
  each is refused with the header unchanged. `count_of` is tested in
  `crates/flui-foundation/tests/generation.rs`: never 0, an own id's count, and above
  `Count::LAST` for another seal and for seal 0.
  `the_testing_constructor_names_the_owner_bound_when_no_seal_is_free`: a table of its own
  with its 4 095 seals held as bare leases, `PipelineOwner::new_in` on it under
  `catch_unwind`, and the message holds `4095`, `BatchSize::NumIterations` and
  `BatchSize::PerIteration`. No test fills `RENDER_SEALS`.
- **Tests of the seams.** `flui-semantics`:
  `a_pointer_act_reaches_the_node_of_a_sealed_render_object`. `flui-runtime`:
  `a_rooted_render_inspection_finds_the_node_its_link_names`,
  `a_runtime_is_refused_as_render_owners_when_its_table_has_no_seal`,
  `a_presentation_is_refused_with_its_window_and_the_reason_when_its_table_has_no_seal`. The
  last two are lib tests under `src/ui_runtime/tests/`, each on a table of its own handed in
  through `with_render_seals`: the first holds every seal as a bare lease and
  `UiRuntime::construct` answers `RenderOwners(AllLeased)`; the second leaves one seal free,
  which the primary owner takes, and `assemble` answers `RefusedAssembly` with its window and
  `RenderOwners(AllLeased)`. `flui-testing`:
  `a_found_element_resolves_to_its_render_object_through_its_name`.
- **A local run.** No CI job runs a bench, and one run in test mode does not reach the bound,
  which shows in criterion's warm-up. The author of the change that builds this record runs
  the four bench targets of §1 in full, each with `cargo bench -p <crate> --bench <target>`.
  A bench added later is held by the constructor's panic at its own first run, not by this
  run.

### Migration

- `flui-foundation`: the shapes of §1 to §4 and `RENDER_SEALS`; `GenDomain` with `PlainKey` for
  every generational marker but `Render`, the three outside the crate included
  (`crates/flui-engine/src/device/slot.rs:14`, `crates/flui-layer/src/scene/id.rs:114`,
  `crates/flui-semantics/src/regions.rs:66`). `flui-rendering`: the slab's ledger, the
  constructors, `render_id_named`, `ResolvedId` and the three fields typed by it, `set_root_id`'s
  answer, the inbox entry, the testing build's panic. `flui-layer`: the pairing key.
  `flui-runtime`: the refusals of §3 and `RenderOwners`.
- Each `as_u64`, `from_u64`, `generation` and `new_gen` of a `RenderId` stops compiling and is
  decided where it stands: a name at a seam of §4, the id through `Display` in a trace field,
  the id itself where its word was a key, `fixture` in a test.
- `RenderId::new(` has 650 sites in 114 files, most of them fixture ids of queues and caches
  that reach no tree. The ones that reach an owner, a tree, a harness or a runtime are found by
  the testing build's panic of §2 over the workspace's tests, not by the file they stand in:
  some stand beside a constructor and others beside a harness or a runtime
  (`crates/flui-runtime/src/ui_runtime/tests/agent_act_read.rs:118`,
  `crates/flui-testing/tests/headless_host.rs:1722`). A site that panics is rewritten on the
  id its tree minted. An assertion of a refusal keeps a fixture id only where its slot is
  vacant, as in the second of the two.
- The 17 benches of §1 that name `BatchSize::SmallInput` name a batch that holds fewer than
  4 095 inputs (`BatchSize::NumIterations` or `PerIteration`). Seven crates whose tests call
  `PipelineOwner::new` name `flui-rendering` with `testing` in their dev-dependencies.
  `crates/flui-devtools` (`tests/tree_observer_inspector.rs:136`) gets the feature only
  through its dev-dependency on `flui-testing` (`Cargo.toml:99`, `:108`), and its own
  `flui-rendering` line names it in the change that builds this record, so the call does not
  rest on another crate's manifest.
- **The documents that teach the old rule are rewritten in the change that builds this one,
  and that change finds them by a search, not by this list.** The rule that changes has four
  parts: a `RenderId` packs a slot with a `Generation`; a render-backed accessibility id, an
  element handle or an inspector link is the packed `RenderId`; an owner and a tree are built
  by `PipelineOwner::new` and `RenderTree::new`; the render slab's ledger is a `GenSlots`. The
  search is `rg` over `docs/`, every `ARCHITECTURE.md` and `README.md`, `docs/plans/specs/`
  and the doc comments of `crates/` and `packages/`, for `RenderId` beside `Generation`,
  `generation` or `generational`, for `new_gen`, `from_u64`, `as_u64`, "packed `RenderId`",
  "render object's id", "render identities", `PipelineOwner::new`, `RenderTree::new`, and for
  `GenSlots` beside the slab. At `7215efd39` it finds these, each rewritten to the rule of
  §1 to §4. The list is that run's result, documents and doc comments alike; the building
  change runs the search again at its own base, and a hit in neither this list nor the hits
  that stay true is decided by the four parts above:
  - `crates/flui-foundation/ARCHITECTURE.md`, "Slot generations" (from `:64`); the crate's
    `README.md`: the example that calls `RenderId::new_gen` and `generation` (`:67-75`), the
    row "Generational (slab index + generation)" (`:99`) and the paragraph "Mint one with
    `new_gen(slab_index, generation)`" (`:228-231`).
  - `docs/architecture.md:128`, "pack the slab index with a 31-bit `Generation`".
  - `docs/agents/rust.md`: the "A new identity" row of "Current forms" (a sealed domain's
    ledger is `SealedGenSlots`, not `GenSlots` with an owner check beside the id), the "ID
    offset" paragraph (`:21-23`) and the "No process-global state" rule (`:33`), which
    `docs/crates.md:13` states too.
  - `crates/flui-rendering/ARCHITECTURE.md`: "Render-tree storage uses a `NodeSlab` with
    generational `RenderId` keys" (`:1422-1426`) and the constructors and compile-fail cases
    named under "Layout and paint contexts lend the UI runtime's text context" (`:1933`,
    `:1983`).
  - `crates/flui-semantics/ARCHITECTURE.md:995` and
    `docs/plans/specs/flui-driver/design.md:358-359`, "its own node, whose id is the render
    object's id": it is the render object's name. `design.md:1082`, "The semantic `ElementId`
    is the published node's generational `RenderId`": it is that node's `SlotName`.
  - `crates/flui-runtime/ARCHITECTURE.md:1155-1157`, "the newest generation reported per
    render slot" and "Element handles are render identities": the newest count, and names.
  - The doc comments of the handle in `crates/flui-protocol/src/tree.rs` (`:111`, `:120`) and
    `tree/handle.rs`, and of the link in `crates/flui-foundation/src/inspect/tree.rs` and
    `link_text.rs`.
  - The doc comments of `GenId` (`crates/flui-foundation/src/id.rs:668-712`, the layout
    `(generation << 32) | index` and "`RenderId` today") and of its shared `new` (`:754-758`,
    "the owning tree's first-generation mint"): a sealed `new` builds a fixture.
  - The doc comments that say a render object is named by its generational id:
    `crates/flui-rendering/src/inspect.rs:8` (`r12`, `r12.2`: by its `SlotName`);
    `crates/flui-semantics/src/identity.rs:11` and `src/accesskit_translation.rs:1366` (the
    accessibility identity follows the name), `:2107` ("a packed generational `RenderId`": the
    packed `SlotName`); `crates/flui-semantics/src/agent/actionability.rs:17` ("addressed by
    the render object's id": by its name); `crates/flui-runtime/src/ui_runtime/agent.rs:605-607`
    (an element handle holds the slot's count in the high 32 bits, `SlotName::as_u64`, not
    `RenderId::new_gen`).
  - The doc comments that say a resolve compares the generation:
    `crates/flui-rendering/src/pipeline/handle.rs:205` (the seal and count, and the attachment
    epoch), `crates/flui-rendering/src/storage.rs:30-33` (its index names a slot, its seal the
    arena and its count the occupant), `crates/flui-rendering/src/pipeline/owner.rs:340-341` (a
    recycled slot carries a new count).
  - The clauses of other ADRs, by the pairs below.

  Hits that stay true and are left: "generational `RenderId`" where it says that a remount is
  a new id or that a reused slot is protected (ADR-0027 `:222`, ADR-0223 `:56`, ADR-0227
  `:28`, ADR-0321 `:62`, `:168`, `crates/flui-rendering/ARCHITECTURE.md:487`, the crate's
  `README.md:24`, `crates/flui-foundation/README.md:9`); ADR-0092, which ADR-0416 supersedes
  whole; the fragments under `changelog.d/`, which record their own changes; the plain
  keys of the other domains (ADR-0304 `:160`, ADR-0305 `:342`), and in doc comments the
  `ElementId` examples (`crates/flui-foundation/src/id.rs:41`, `:1156-1158`), the plain key's
  `from_u64` (`:797-799`) and the drag offer's id (`crates/flui-native/src/drag/offers.rs:43`).
  A test helper that calls `RenderId::new_gen`
  (`crates/flui-semantics/src/accesskit_translation.rs:1521-1524`) stops compiling and is
  decided as the paragraph on `new_gen` above says.
- New in the same change: in `docs/agents/render.md` a rule a reader holds, that owner state
  which keeps an id from an argument is a `ResolvedId` and its method gets a row in
  `a_render_id_of_another_owner_resolves_nowhere`; in `docs/agents/tests.md` a rule a reader
  holds, that a bench whose input holds an owner names a batch below 4 095, and the same in
  "Benchmarks" of `docs/testing.md`; a `docs/gaps.md` entry for the element tree; a
  `changelog.d` fragment.
- Four records say that a run numbers its elements from the start (ADR-0502, ADR-0421,
  `crates/flui-cli/README.md`, `crates/flui-driver/ARCHITECTURE.md`). They stay true: a new
  process starts every floor at 0.

**The clauses this record supersedes.** Each row names the old record and the clause that the
pair of header links, `Supersedes` here and `Superseded-by` there, covers; the rest of each
section stands.

| Superseded | By | For |
|---|---|---|
| [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) §2, "`GenSlots`, one bookkeeping" as the one ledger (`:80`), and a slot's first and last value | §2 | a sealed arena has a ledger of its own over the same bookkeeping, mints from its lease's floor, closes a slot at `Count::LAST`, and hands out a `SealedRelease` whose commit is checked in every build. `GenSlots` with its `Release`, the peek and the commit stand |
| ADR-0313 §3, the row of the render tree's slab (`:115`) | §2 | the slab holds a `SealedGenSlots` and a resolve compares seal and count. Its calls stand: `mint_fresh` for a new slot, `peek` before a slot is emptied, `commit` after. The other rows stand |
| [ADR-0252](ADR-0252-layout-walk-leases-nodes-on-demand.md), item 1 of its decision, "`occupant: Option<Generation>`" (`:43`), "a `GenSlots` ledger parallel to the slots" (`:46`) and "The ledger holds a slot's generation" to "refuses the last occupant's id of a retired slot too" (`:52-58`), with the lines of "Slots and lease" that repeat them (`:155`, `:160`, `:163`), and the generation check item 3 names (`:82`) | §2 | the ledger is a `SealedGenSlots`, holds a slot's count and retires the slot at `Count::LAST`; the header holds the occupant's count, 0 while it has none, and an id resolves while the header equals the count its word carries under the ledger's seal. The rest of the item stands |
| [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md) §1, for a sealed key, and through it the upper half that ADR-0313 §1 types as a `Generation` | §1 | 63 bits are a seal, a 25-bit `Count` and a 26-bit slot. A plain key and `DOMAIN_BIT` stand |
| ADR-0320, "a render-backed `AccessibilityNodeId` is the packed `RenderId`" (`:21-22`), and the same sentence of [ADR-0204](ADR-0204-synthetic-semantics-nodes.md) (`:20-21`) | §4 | it is the packed `SlotName` of the render object |
| ADR-0320 §2, "and `RenderId::from_u64` refuses a synthetic value" (`:105-106`) | §1, §4 | a `RenderId` has no `from_u64`. `SlotName::from_u64` refuses a synthetic value, whose `DOMAIN_BIT` is above the widest count. The first half of the clause stands: no render id and no name carries `DOMAIN_BIT` |
| [ADR-0097](ADR-0097-no-process-global-state-gate.md) §2, its list of permanent global state | §3 | the list gains the seal table of a sealed id domain |
| [ADR-0238](ADR-0238-flui-driver-protocol.md) §4, the sentence on a handle's suffix (`:95-96`) | §4 | the suffix is the element's count, where that is not 1. "As short as the tree is small" holds for the first 4 095 arenas of a process |
| [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §3, "`PipelineOwner::new` and `new_with_capacity` take the handle" (`:204`) | §3 | `try_new` and `try_new_with_capacity` take it, and the two named there exist in a testing build. No constructor without the handle and no `Default` stand |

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

The fraction of its counts past which a returned seal is spent is a parameter of this option.
It trades the two failures §1 prices: what a lease guarantees a slot, whose end costs under
300 bytes, against the counts a table gives before it refuses every later owner for good.

| A seal is spent in its last | A lease guarantees a slot | Its time at 120 Hz, one recycle a frame | Counts of a table | One owner at a time: long-lived, replaced every frame | 100 busy owners at once: long-lived, replaced every frame (the earliest) |
|---|---|---|---|---|---|
| half | 16 777 216 ids | 38.8 h | 6.87 × 10¹⁰ | 18.1, 9.1 years | 66, 33 days |
| quarter | 8 388 608 | 19.4 h | 1.03 × 10¹¹ | 27.2, 13.6 years | 99, 50 days |
| **eighth** | 4 194 304 | 9.7 h | 1.20 × 10¹¹ | 31.7, 15.9 years | 116, 58 days |
| sixteenth | 2 097 152 | 4.9 h | 1.29 × 10¹¹ | 34.0, 17.0 years | 124, 62 days |
| never, while a count is left | 1 | one release | 1.37 × 10¹¹ | 36.3, 18.1 years | 133, 66 days |

A lifetime of `L` frames takes `L + 1` counts (§3), so each time of the last two columns is
`L / (L + 1)` of its long-lived figure, and half when owners are replaced every frame. Every row
scales alike, so the choice below does not depend on how often owners are replaced.

The eighth is chosen. The driver on exhaustion asks that a process which replaces its
presentations for years does not meet the refusal, and from half to an eighth the table gains
75% for a guarantee that still outlasts a working day of one recycle a frame. Each halving
after it adds a fourteenth or less and halves the guarantee again. Half buys the larger
guarantee with the budget of the failure that costs more. The last row is a table that leases
its lowest floor whatever it is: a late owner then closes a slot at each release, grows by a
slot for every node it removes and ends at the panic of 2²⁶ slots, which is a leak and a panic
in place of a typed refusal.

Six more forms of this option were weighed and left out.

- A slot that outruns its seal could take a second seal, so no slot closes. It spends the
  seals that bound the number of owners to save under 300 bytes per 33 554 431 recycles.
- A pool per thread needs no atomics. It loses seals with its thread (§3).
- A name counted from the lease's floor would read `e12` in every arena. Each seam that makes
  a name would then hold a copy of a floor, where `name` is a function of the id.
- The packed word as a public `u64` for keys inside the process, with the conversions to a
  published number forbidden by a lint or by a list of seams. `NodeId(id.bits())` would
  compile, and nothing needs the number: every key use orders, compares or hashes, which the
  id does (§1).
- `ResolvedId` on every queue and list of the owner, so that no state of it holds a bare id. The
  dirty lists and the paint queue are filled by commits that resolve first, and their unit
  tests fill them with fixture ids and no tree; the three places an argument is kept are
  typed, and the rest is a row each of the test.
- A slab that recycles a slot only while `R` others are free, so that recycles rotate over
  `R` slots. It divides what a lifetime's releases take from its seal by `R`, and multiplies
  the 116 days of §3 by nearly as much (each lifetime still adds its one count), for `R` idle
  slots an owner. It changes which slot an insert after a
  removal takes, which the slab's tests of a closing slot rely on (`age_free_head`,
  `storage/node_slab.rs:312`), and no run has shown a process near the bound. Revisit names
  it.

Two rungs for a bench that keeps too many owners were weighed too. The batch size is an
argument of `Bencher::iter_batched` and `iter_batched_ref`, and the two on clippy's
`disallowed-methods` would mark the 23 of their 42 calls under `crates/` and `packages/` whose
inputs hold no owner. A
helper of the bench files that hands out the batch size is a convention with one more name.
The constructor's panic at the first run is what is left (§3).

### 2. A seal inside the 31-bit generation word

- Good, because the resolve is not edited: the ledger stores the whole word and the existing
  compare of `Generation` refuses a foreign id.
- Good, because every table that stores a `Generation` is closed with it, the local inbox among
  them, and `GenId` keeps one layout.
- Bad, because the count is 19 bits. A slot carries 524 287 ids on a fresh seal, 73 minutes
  of one recycle a frame at 120 Hz, and 65 536 on the latest lease, 9.1 minutes; the slot then
  closes and the owner's seal is spent at its drop.
- Bad, because a table then gives 1.88 × 10⁹ counts, 181 days of one owner at that rate: a
  process that replaces such a presentation every hour takes two lifetimes from a seal and is
  refused for good after 8 190 hours, about 341 days. With a seal spent at half its counts
  the same process is refused after 4 095 hours.
- Bad, because the element tree cannot take the form: its close is a panic, and 524 287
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
- Bad, because it closes two methods of 50: the marks, queries, edits and relocations still take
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
- Bad, because the brand is lexical: `LCellOwner::scope` and `generativity::make_guard!`
  (`CAD97/generativity@1667c683 src/lib.rs:171-185`) bind the owner inside a closure or a
  block, and `TCell` allows one owner per marker type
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
- The layout is three constants and the spent fraction a fourth, `SPENT_FLOOR`. Another row of
  §1's table moves the bound of 4 095 owners, of 2²⁶ slots or of the counts, and changes how
  ids read in the traces of a run and nothing else; another row of option 1's table of
  fractions moves a lease's guarantee and the table's counts and no id.
- Revisit when the element tree's record lands (the two ledgers should then share one form and
  one row of "Current forms"), when a process needs more than 4 095 render owners at once, when
  a run shows a process within a year of `AllSpent` (the slab then rotates its recycles over
  spare slots, the form left out under option 1), when the perf scenarios show the resolve past
  ADR-0396 §3's bound, when a plugin entry point can carry a table and return its lease at an
  unload, when a fourth by-id entry keeps its id, when AccessKit's `NodeId` widens, or when a
  second mint of `UiRuntimeId` appears.
- Crate versions read for this record: sharded-slab 0.1.7 (the version `Cargo.lock` pins), salsa
  0.29.0, slotmap 1.1.1 (the same), criterion 0.8.2 (the same), qcell 0.5.5, generativity 1.2.1,
  bevy 0.20.1, accesskit 0.25.2 (the same).
