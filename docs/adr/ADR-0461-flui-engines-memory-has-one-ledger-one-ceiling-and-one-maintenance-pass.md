# ADR-0461: flui-engine's memory has one ledger, one ceiling and one maintenance pass

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0237](ADR-0237-window-state-and-host-notices.md) decision 9 (pressure reaches
  every receiver: kept; this record says what the engine's receiver frees),
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §3 (the attachment cache: on acceptance this record supersedes its byte bound, its idle rule
  and its pressure rule, and keeps the cache as a holder),
  [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md) (no
  allocation on a warm frame), [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (rows; its `ReplayResources::reclaim(ReclaimMode)` becomes a holder's eviction on acceptance),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (an out-of-memory frame reclaims through §4 here; the slot's `DamageTracker` owns owed damage).
  The change that builds this record rewrites the memory rows of
  `crates/flui-engine/ARCHITECTURE.md`, the docs of `RasterBackend::reclaim_transient` and
  `FramePainter::finish_frame`, and the line of `docs/gaps.md` ("The engine's limits its code does
  not lift yet") that says no cap covers the engine's memory.
- **Sources:** `gfx-rs/wgpu@v31.0.1`; Skia `chrome/m161`; `flutter/flutter@3.50.1`;
  `zed-industries/gpui@72729192`; `linebender/vello@v0.12.1`; Android `ComponentCallbacks2`;
  cited inline

## Context and problem statement

What holds memory in `flui-engine`, at `00d5190a92`:

| Fact | Evidence |
|---|---|
| About 25 caches, pools and atlases each enforce their own byte or count limit, at insert or at the end of a frame, and nothing sums them: the recording cache 64 MiB, the buffer pool 64 MiB, the layer texture pool's idle budget 64 MiB, the path cache 16 MiB, the 3D mesh cache 64 MiB, the multisample attachments 192 MiB (ADR-0454 §3), the image cache with up to 4 atlas pages, glyph pages up to 4096² | `record/cache.rs:51`, `resources/buffer_pool.rs:45`, `resources/texture_pool.rs:13,17`, `record/path_cache.rs:34,589`, `scene3d/resources.rs:16-38`, `resources/texture_cache.rs:31`, `resources/glyph_atlas.rs:54` |
| Each holder ages its entries by its own frame counter: 120 frames for the texture pool, the path cache and the attachments, 60 for 3D attachments and materials; the recording cache evicts by bytes only | `resources/texture_pool.rs:17`, `record/path_cache.rs:31`, `scene3d/bindings.rs:15`, `scene3d/resources.rs:20` |
| The device's ledger admits prepared resources against 256 MiB GPU and 128 MiB CPU; a window's retained target and its spare reserve through it, and so do the early-Z depth attachments, per frame; pools and caches are outside it | `device/domain.rs:1-2,11-57`, `frame/retained_target.rs` |
| `reclaim(Critical)` reaches the painter and the blit, never a window's retained target or spare | `gpu_context.rs:964-971` |
| The end of a frame runs five maintenance passes: `end_frame_maintenance`, `settle_recording_cache`, the recording cache's `end_frame`, the texture pool's `end_frame`, and, when idle or when no window is shown, `reclaim_transient_pools`, which keeps glyphs, pipelines and recordings warm | `painter.rs:492,872,1282`, `record/cache.rs:552`, `resources/texture_pool.rs:353` |
| Evicting any image or resetting an atlas advances the recording cache's epoch, which drops every kept recording, those of shapes and text included, and the bind-group epochs; an image budget that evicts each frame keeps the cache empty | `painter.rs:897-902`, `record/cache.rs:218-228` |
| A frame reports the recording cache's bytes and nothing else about memory | `flui-foundation/src/raster_counters.rs:129` |
| `DrawItem` metadata of a frame's records is in no budget | `docs/gaps.md`, "The engine's limits its code does not lift yet" |

The host maps Android's trim levels to pressure: `RUNNING_CRITICAL` and `COMPLETE` to `Critical`,
`RUNNING_MODERATE`, `RUNNING_LOW`, `BACKGROUND` and `MODERATE` to `Moderate`, and `UI_HIDDEN` to
none (`crates/flui-native/src/lifecycle/android.rs:60-85`), so `Critical` can arrive while a window
is shown.

The question: who owns the engine's memory, what bounds it, and what does pressure free?

## Decision drivers

- **Every byte counted once,** by the holder that owns it, including targets and attachments.
- **A bound on what is kept for reuse,** inside a frame as well as at its end; what the open frame
  needs is never refused, only reported.
- **One eviction order** across holders, on one clock.
- **Eviction keeps what depends on it correct:** a recording never samples an evicted slot.
- **Pressure frees what it says,** and never what the visible frame stands on.
- **No cost on a warm frame** (ADR-0328), and the ledger's total checked against wgpu's own.

## Considered options

1. Keep the per-holder constants and add the retained target to `reclaim(Critical)`.
2. Holders report their bytes when polled, one ceiling over everything, one end-of-frame pass.
3. Charge at insert: every entry a holder keeps carries a charge into one raster-thread ledger,
   one budget over what is kept for reuse, eviction asked of holders by one clock, at chunk boundaries and
   at the end of the frame.
4. Size each cache from the window, as Flutter's Skia path does (`w × h × 12 × 4`,
   `shell/common/shell.cc:1155-1160`), without a shared bound.

## Decision

Chosen option: 3, because a charge made where the bytes are made is counted once and at once,
and one clock gives eviction a meaning across windows and runtimes.

### §1. The ledger and its classes

`resources::memory::MemoryLedger` (row 2) is owned by `GpuResources`, so every painter, whether a
context's, a headless renderer's or a caller's, has one; the context's retained targets charge the
same ledger through an `Rc` handle. It is owner-thread state (`Rc`, `Cell`) on the raster thread.

A holder's entry carries a `Charge`, made by `MemoryLedger::charge(holder, class, bytes)` and
given back on drop, so a byte is added when the object is made and subtracted when it goes. Each
charge has one class:

- **Pinned:** what the open or the shown frame reads: the shown slot's retained target while it is
  valid, the open frame's targets and attachments. An invalidated target is not pinned.
- **Cache:** what a later frame reuses and could rebuild: recordings, paths, images, glyph pages,
  pipelines, LUTs, 3D meshes and materials.
- **Transient:** what only saves an allocation: the buffer, uniform and layer texture pools, the
  multisample and early-Z attachments between frames, and the frame's
  `DrawItem` metadata.
- **Spare:** each slot's spare retained target, which a partial frame reuses (ADR-0464). It lives
  in the slot's `FrameProtocol`, out of the painter's reach, so it is counted outside the budget,
  as pinned bytes are, and its slot drops it when it goes unused for 120 of the slot's frames;
  `GpuContext::reclaim` walks the slots for every reclaim (§4), after the painter's eviction and
  once the frame that may hold the painter has returned it, the out-of-memory reclaim of ADR-0460
  §2 included.

`Holder` is a fixed, exhaustive enum, and `MemoryLedger::charge` takes it; whether every holder
charges what it makes is checked against wgpu's own count (Confirmation). The device ledger keeps
admitting submissions; its byte fields go, so a retained target is charged once, to
`Holder::RetainedTargets`.

### §2. The clock

The ledger keeps a `DrawTick`, a context-wide `u64` that only increases. The executor advances it
once per turn that draws, before the turn's first frame, so the windows one turn draws share a
tick and two windows age an entry as fast as one; a headless renderer and a caller's painter,
which draw one frame at a time, advance it per frame. Every entry records the tick of its last
use; holders' own frame counters go. Ages are counted in ticks and keep today's values (120 for
pools, paths and attachments, 60 for 3D attachments and materials), so a window that redraws once
every few seconds keeps its entries as long as today, and a stall does not age anything. An entry
used at the current tick is never evicted. Nothing ages while nothing draws: a context whose
windows stop drawing releases through the executor's idle timer (`executor/idle.rs`, 10 s), as
today.

### §3. The budget and one eviction order

The budget bounds the cache and transient classes; pinned bytes are outside it and reported, as
Skia keeps a surface outside its resource budget. The budget is the larger of 256 MiB (Skia's
default, `GrResourceCache.h:91`, `graphite/ContextOptions.h:130-133`) and `w × h × b × 12` summed
over shown slots, `b` the bytes per pixel of each slot's content format, unless
`GpuInit::memory_budget` sets it; the host passes `AppConfig::memory_budget` through, and the
value survives a device rebuild. A budget below the pinned bytes keeps nothing beyond the open
frame.

A charge never evicts: `MemoryLedger::charge` records the bytes and answers whether the budget
still holds. Eviction is run by the painter, which owns every holder, at the points where no
holder is mid-change: before each chunk is recorded or spliced, after each offscreen layer, and
in the frame's pass (§4). So a frame passes the budget by at most what one chunk or one layer
charges, and the excess is reported. Eviction takes one order: transient before cache, oldest
tick first, never an entry used at the current tick. It asks each holder
`evict_oldest(before: DrawTick) -> usize`, the bytes freed; an atlas evicts and reports by page,
so an eviction that frees no page frees nothing and ends the holder's turn. A loop over holders
ends when the budget holds or no holder made progress.

Nothing is pushed from one holder to another when an entry goes. Every image entry and glyph slot
carries a `Generation` that changes whenever its texels can change (eviction, a re-placement by
the atlas's own LRU or growth, an atlas reset), and a recording stores the generation of each
image and glyph it names. A splice checks each against its holder: all present at the same
generation, the recording is spliced and each entry is marked used at the current tick, which
also keeps it from eviction for the rest of the frame; otherwise the recording is dropped and the
chunk records again. The replay's image bind groups are keyed by key and generation, so a
binding to an evicted texture never matches and ages out as a transient entry. The recording
cache's resource epoch, its whole-cache drop on any eviction or lost glyph slot, and the
bind-group epochs go; a font-source switch and a reclaim drop the cache as the reset of the
holders they are.

Two other forms were weighed: a reverse index from each key to the recordings that name it, which
misses the slots an atlas evicts in its own allocation path and pushes a change into a holder
that may be mid-change; and a lease a recording holds on its slots, as an external texture's
draw does (`resources/external_textures.rs:134`), which would keep every kept recording's
images from eviction. Skia checks an atlas location's plot generation when a cached draw is
reused (`GrAtlasManager::hasGlyph`, `GrDrawOpAtlas.cpp:137-142`, chrome/m161), the form chosen
here.

### §4. One pass, and pressure

`FramePainter::finish_frame` ends every painter frame and runs the ledger's one pass, so a context,
a headless renderer and a caller's painter share it. The pass runs the holders' rewinds (buffer and uniform
pools, the glyph atlas's frame close), then age eviction, then eviction to the budget. It replaces
`end_frame_maintenance`, `settle_recording_cache`, the recording cache's and the texture pool's
`end_frame`, and `reclaim_transient_pools`; `ReclaimMode` goes, and a reclaim is a target for the
same eviction:

| Request | Frees |
|---|---|
| idle release, no window shown (`reclaim_transient`) | the transient class |
| `Moderate` | the transient class, and the cache class down to half the budget |
| `Critical` | the transient and cache classes, every spare target, the retained target of every slot not shown and every invalidated target |

A window that is shown keeps its committed target under `Critical`: it is what the screen shows,
and dropping it would make the next frame allocate the largest object the window holds while the
system is shortest of memory. A slot whose target goes, by `Critical`, by eviction or by the idle
release, has `Full(Resync(RasterReset))` owed in its `DamageTracker` (ADR-0460 §3), one writer for
every cause; the host's `RasterBase` is unchanged, since the screen still shows its frame.

### §5. Report

`flui_foundation::EngineMemory` is one snapshot: pinned, cache and transient bytes, the budget,
and bytes by `MemoryHolderKind`, an enum `flui-foundation` owns and the engine maps its `Holder`
to. `RasterCounters::memory` carries the snapshot of the frame's pass, and folding two counters
keeps the later snapshot instead of adding them. `HeadlessRenderer::memory()` reads the ledger at
any time, after a reclaim included. `RasterCounters::recording_cache_bytes` goes.

### Consequences

- Good, because every byte the engine keeps is charged once, at the point it is made, and one
  clock and one order decide what goes.
- Good, because a kept recording stays correct when what it samples is evicted.
- Good, because `Critical` frees every byte a frame can rebuild while the visible frame stays.
- Bad, because the ledger counts what the engine asked for, not what the driver holds; the
  comparison with wgpu's counters bounds the difference in tests only.
- Bad, because pinned bytes are unbounded by design: many large windows hold their targets.
- Neutral, because each charge is a `Cell` add on insert and a subtract on drop.

### Confirmation

- A scenario that draws 10 000 clip masks, 2 000 images and a 4K window in `Rgba16Float` holds
  cache and transient bytes at or under the budget at every chunk boundary, pinned reported, and makes
  0 texture creations on its warm frames.
- A test through `HeadlessRenderer` with wgpu's `counters` feature: the ledger's GPU total and
  wgpu's buffer and texture bytes agree within 5 % after a scenario that fills every holder.
- A kept recording whose image or glyph slot was evicted, re-placed by the atlas's own LRU or
  growth, or reset since it was recorded is dropped at its splice and recorded again; a spliced
  recording's images and glyphs survive a charge later in the same frame. Under an image budget
  that evicts every frame, chunks of shapes and text alone keep their recordings.
- The idle release leaves recordings, glyphs, images and pipelines in place
  (`an_idle_reclaim_empties_the_transient_pools_and_the_next_frame_replays` keeps passing).
- `Critical` leaves cache and transient at zero, keeps the shown target, drops the hidden one, and
  that slot's tracker owes `Full(Resync(RasterReset))`; `Moderate` leaves the cache at most half
  the budget.
- Two runtimes' windows on one context: ages follow `DrawTick`, and neither window's entries age
  by the other's epochs.
- Two windows drawing at 60 Hz age a pooled texture in the same two seconds as one window; a
  window whose frames end with no damage still ages its entries; `Critical` through
  `GpuContext::reclaim` drops a hidden slot's retained target.
- An atlas whose evictable entries share pages with live ones frees no bytes, and the pass ends.
- `warm_frame_allocations` and a counting test through `HeadlessRenderer` hold 0 allocations.
- `rg` finds none of the byte constants of Context, `MULTISAMPLE_ATTACHMENT_BYTES`,
  `end_frame_maintenance`, `settle_recording_cache`, `reclaim_transient_pools`, `ReclaimMode`,
  `recording_cache_bytes`, `advance_epoch`, `take_slots_lost` or a bind-group epoch. The change
  that builds this rewrites the "Invalidation" paragraph of `crates/flui-engine/ARCHITECTURE.md`
  ("advances the epoch, which drops every entry").

## Pros and cons of the options

### 1. Constants plus the retained target

- Good, because it is a few lines.
- Bad, because the total stays the sum of constants nobody chose together, and eviction keeps
  five orders on five clocks.

### 2. Polled holders, one pass

- Good, because holders keep their structure.
- Bad, because each holder's `held()` is a second copy of its own state, checked only against
  itself, and a ceiling checked at the end of a frame does not bound the frame's peak.

### 3. Charge at insert, one clock

- Good, because the count is made where the bytes are, once, and Skia's caches charge the same
  way (`fBudgetedBytes` added on insert and subtracted on purge, `graphite/ResourceCache.cpp`).
- Bad, because every entry carries a charge and every holder answers `evict_oldest`.

### 4. Window-sized caches

- Good, because the bound scales with the screen.
- Bad, because it bounds each cache and leaves targets, pools and attachments unbounded; Flutter's
  raster cache has no byte limit (`flow/raster_cache.h:72-92,141`).

## More information

- Skia frees scratch resources first when asked for bytes (`GrResourceCache.cpp:633-650`), and
  Flutter's Skia path cleans up after 15 s unused (`shell/common/rasterizer.cc:52,737`) and clears
  its render-target cache on a low-memory warning (`rasterizer.cc:173-204`), not the frame it
  shows.
- wgpu 31 reports buffer and texture bytes with its `counters` feature
  (`wgpu-types/src/counters.rs:108-138`); its `MemoryBudgetThresholds` would refuse the pinned
  bytes this record admits and escalate them through ADR-0460 to a lost device, so the engine does
  not set it.
- GPUI's atlas has no byte budget (`crates/gpui_wgpu/src/wgpu_atlas.rs:24,92,648-652`); Vello's
  glyph atlas evicts entries older than 64 frames (`glifo/src/atlas/cache.rs:54-69`).
