# ADR-0461: flui-engine's memory has one ledger, one ceiling and one maintenance pass

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0237](ADR-0237-window-state-and-host-notices.md)
  decision 9 (pressure reaches every receiver: kept; this record says what the engine's receiver
  frees), [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md) (no
  allocation on a warm frame), [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (rows; `ReplayResources::reclaim(ReclaimMode)`), [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (an out-of-memory frame reclaims under `Pressure(Critical)`). The change that builds this record
  removes the "no cap covers the engine's whole memory" line from `docs/gaps.md` ("The engine's
  limits its code does not lift yet") and rewrites the memory rows of
  `crates/flui-engine/ARCHITECTURE.md`.
- **Sources:** `gfx-rs/wgpu@v31.0.1`; Skia `chrome/m161`; `flutter/flutter@3.50.1`;
  `zed-industries/gpui@72729192`; `linebender/vello@v0.12.1`; Android `ComponentCallbacks2`;
  `IDXGIAdapter3`; cited inline

## Context and problem statement

What holds memory in `flui-engine`, at `00d5190a92`:

| Fact | Evidence |
|---|---|
| About 25 caches, pools and atlases each enforce their own byte or count limit, and nothing sums them: the recording cache 64 MiB, the buffer pool 64 MiB, the layer texture pool's idle budget 64 MiB, the path cache 16 MiB, the 3D mesh cache 64 MiB, the image cache with up to 4 atlas pages, glyph pages up to 4096², 32 colour LUTs, 128 fragment pipelines, 256 materials | `record/cache.rs:51`, `resources/buffer_pool.rs:45`, `resources/texture_pool.rs:13,17`, `record/path_cache.rs:34`, `scene3d/resources.rs:16-38`, `resources/texture_cache.rs:31`, `resources/glyph_atlas.rs:54`, `filters/lut.rs:38`, `pipelines/fragment_program.rs:49`, `scene3d/bindings.rs:18` |
| The device's ledger admits prepared resources only (256 MiB GPU, 128 MiB CPU, 65 536 objects); no cache, pool, atlas or retained target is charged to it | `device/domain.rs:11-57,103-141` |
| Each window keeps a full-size retained target and a spare, and `reclaim(Critical)` reaches neither: it reclaims the painter and the blit only | `frame/retained_target.rs:12-18`, `gpu_context.rs:964-971` |
| The end of a frame runs five maintenance passes, each with its own rule: `end_frame_maintenance`, `settle_recording_cache`, the recording cache's `end_frame`, the texture pool's `end_frame`, and `reclaim_transient_pools` on idle | `painter.rs:872,1282,492`, `record/cache.rs:552`, `resources/texture_pool.rs:353` |
| A frame reports the recording cache's bytes and nothing else about memory | `flui-foundation/src/raster_counters.rs:129` |
| A clip mask atlas is bounded per submission but does not survive the frame, and `DrawItem` metadata is in no budget | `replay/clip.rs:51,135`; `docs/gaps.md`, "The engine's limits its code does not lift yet" |

What the platforms and wgpu offer: wgpu 31 has no public query for the adapter's memory budget.
`MemoryBudgetThresholds::for_resource_creation` (`wgpu-types/src/instance.rs:358`) makes a
creation fail as out-of-memory once usage passes a percentage of the native budget, on Direct3D
12 (`IDXGIAdapter3::QueryVideoMemoryInfo`, `wgpu-hal/src/dx12/suballocation.rs:555-566`) and on
Vulkan with `VK_EXT_memory_budget`; Metal has none (`wgpu-hal/src/metal/device.rs:2374`).
`Device::get_internal_counters` reports buffer and texture bytes only with wgpu's `counters`
feature, and `generate_allocator_report` answers on Vulkan and Direct3D 12 only. Android delivers
`TRIM_MEMORY_UI_HIDDEN` and `TRIM_MEMORY_BACKGROUND` since API 34, and Direct3D 12 signals a
budget change through `RegisterVideoMemoryBudgetChangeNotificationEvent`.

The question: who owns the engine's memory, what bounds its total, and what does pressure free?

## Decision drivers

- **A total bound.** The engine's memory has a ceiling that every holder counts against, the
  multisample attachments and retained targets included.
- **One owner of the policy.** One pass decides what is evicted, in one order, by one recency.
- **Pressure frees what it says.** `Critical` leaves only what the next frame cannot draw
  without, and what it drops is owed back as a full frame.
- **Measured, not guessed.** A frame reports the engine's bytes by holder, at no allocation.
- **No cost on a warm frame** (ADR-0328): the ledger allocates nothing per frame.

## Considered options

1. Keep the per-cache constants and add `RetainedTarget` to `reclaim(Critical)`.
2. One ledger: every holder reports its bytes and can evict by age; one ceiling over all of them;
   one end-of-frame pass; pressure levels defined over the ledger's classes.
3. Charge every allocation to the device ledger with an RAII charge, as prepared resources are.
4. Size every cache from the window, as Flutter's Skia path does (`physical_width ×
   physical_height × 12 × 4`, `shell/common/shell.cc:1155-1160`), with no shared ceiling.

## Decision

Chosen option: 2, because it bounds the total and gives eviction one order without moving the
objects out of the holders that know how to rebuild them.

### §1. The ledger and its holders

`device::memory::MemoryLedger` (row 1) belongs to the context and lives on the raster thread as plain
state owned by `GpuContext` and its headless twin, with no cell or lock. Every
holder implements `MemoryHolder`:

```rust
pub(crate) trait MemoryHolder {
    fn holder(&self) -> Holder;                    // a fixed, exhaustive enum
    fn held(&self) -> HeldBytes;                   // { gpu, cpu } of its objects
    fn oldest_use(&self) -> Option<FrameStamp>;    // its least recently used evictable entry
    fn evict_before(&mut self, stamp: FrameStamp, bytes: usize) -> usize; // frees, returns bytes
    fn end_frame(&mut self, frame: FrameStamp);    // rewinds per-frame state, evicts nothing
}
```

`Holder` names each holder: recording cache, path cache, buffer pool, uniform pool, layer texture
pool, image cache, glyph atlas, clip masks, LUTs, fragment pipelines, 3D meshes, 3D materials,
retained targets, prepared resources. A holder's bytes are either pinned (the shown slot's current
retained target, the open frame's targets, prepared resources under their permits) or evictable;
`HeldBytes` keeps the two apart. The device ledger of prepared resources stays the admission of
those resources and is read as one holder, so their bytes have one source.

The byte constants of the holders go; their count limits stay, since they bound a structure
(pipelines, materials, LUTs), not bytes.

### §2. One ceiling

`EngineMemory::ceiling` is the larger of 256 MiB (Skia's Ganesh and Graphite default,
`GrResourceCache.h:91`, `graphite/ContextOptions.h:130-133`) and the sum over shown slots of
`width × height × 4 × 12` (Android's and Flutter's per-surface sizing), unless the application sets
it (`EngineConfig::memory_ceiling`). On Direct3D 12 and on Vulkan with the memory budget extension
the engine sets `MemoryBudgetThresholds::for_resource_creation` to 90, so an allocation the device
cannot hold fails as out-of-memory (ADR-0460) instead of losing the device.

The pass evicts while evictable plus pinned bytes exceed the ceiling, oldest use first across
holders, as Skia purges by least-recent use across its queues
(`graphite/ResourceCache.cpp:657-700`). An entry used in the open frame is never evicted. Pinned
bytes above the ceiling are reported, not refused: the frame needs them.

### §3. One pass

`MemoryLedger::end_frame(frame, &mut holders)` runs once after the frame's last submit, where
`end_frame_maintenance` runs today, and replaces the five passes:

1. each holder's `end_frame` (buffer and uniform rewinds, glyph atlas frame close);
2. eviction of entries unused for 120 frames, the texture pool's and path cache's age today;
3. eviction to the ceiling (§2).

The idle release (`reclaim_transient`) is the same pass with the age set to now.

### §4. Pressure

`RasterBackend::reclaim(level)` runs the pass with a target:

| Level | Frees | Owes |
|---|---|---|
| `Moderate` | evictable bytes down to half the ceiling | nothing |
| `Critical` | every evictable byte, the spare of every slot, and the retained target of every slot | a full frame to each slot whose target went (`Full(Resync(RasterReset))`) |

A full frame after `Critical` costs one repaint per window, and the platforms ask for exactly this:
Android's `TRIM_MEMORY_UI_HIDDEN` and `BACKGROUND` mean the UI is not shown, and Flutter clears
its render-target cache on the same notice (`shell/common/rasterizer.cc:173-204`).

### §5. Report

`RasterCounters::memory` is a fixed array of `HeldBytes` indexed by `Holder`, plus the ceiling,
filled by the pass: no allocation. A development build with wgpu's `counters` feature adds
wgpu's own buffer and texture bytes beside it for comparison.

### Consequences

- Good, because the engine's memory has a total, a report by holder, and one eviction order.
- Good, because `Critical` frees the largest objects a window holds.
- Bad, because the ceiling is the engine's count of what it allocated, not the driver's: padding,
  alignment and driver copies are outside it; the comparison in §5 shows the difference.
- Bad, because a pinned target set larger than the ceiling (many large windows) is reported, not
  bounded.
- Neutral, because a window's first frame after `Critical` is full.

### Confirmation

- A scenario that draws 10 000 clip masks, 2 000 images and a 4K window holds evictable plus
  pinned bytes at or under the ceiling at every frame end, multisample attachments counted.
- A test per holder that `evict_before` frees what `held` reported, and that `held` equals the sum
  of its entries.
- `Critical` leaves `RasterCounters::memory` with zero evictable bytes and no retained target, and
  the next frame of each slot is full; `Moderate` leaves at most half the ceiling evictable.
- An entry used in the open frame survives an eviction to a ceiling of zero.
- `warm_frame_allocations` and a counting test through `HeadlessRenderer`'s frame path hold 0
  allocations with the ledger.
- The byte constants named in Context are gone (`rg`).

## Pros and cons of the options

### 1. Constants plus the retained target

- Good, because it is a few lines.
- Bad, because the total stays the sum of 25 constants nobody chose together, and eviction keeps
  five orders.

### 2. One ledger, one ceiling, one pass

- Good, because eviction crosses holders by recency and the total has a bound and a report.
- Bad, because every holder implements the trait and keeps its own recency stamps.

### 3. An RAII charge per allocation

- Good, because no holder can forget a byte.
- Bad, because a charge per buffer, glyph and recording adds a lock and a record per allocation on
  the frame path, against ADR-0328, for bytes the holder already counts.

### 4. Window-sized caches without a ceiling

- Good, because the bound scales with the screen.
- Bad, because it bounds each cache, not the total, and leaves the retained targets and pools
  out, as Flutter's raster cache has no byte limit (`flow/raster_cache.h:72-92,141`).

## More information

- Skia frees scratch resources first when asked for bytes (`GrResourceCache.cpp:633-650`) and
  runs `performDeferredCleanup` after 15 s unused on Flutter's Skia path
  (`shell/common/rasterizer.cc:52,737`).
- GPUI's atlas has no byte budget and frees a texture when its tiles are unreferenced
  (`crates/gpui_wgpu/src/wgpu_atlas.rs:24,92,648-652`); Vello's glyph atlas evicts entries older
  than 64 frames (`glifo/src/atlas/cache.rs:54-69`).
