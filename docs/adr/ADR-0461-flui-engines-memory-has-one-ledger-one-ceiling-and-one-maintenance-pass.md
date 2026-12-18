# ADR-0461: flui-engine's memory has one ledger, one ceiling and one maintenance pass

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-16
- **Related:** [ADR-0237](ADR-0237-window-state-and-host-notices.md) decision 9 (pressure reaches
  every receiver: kept; this record says what the engine's receiver frees),
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §3 (the multisample attachment cache: when it is built it is a holder of this ledger, under its
  budget and order, with no byte bound of its own),
  [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md) (no
  allocation on a warm frame), [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (rows: the replay's reclaim keeps its scratch release, and its pools are holders here),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (an out-of-memory frame reclaims through §4 here; the slot's `DamageTracker` owns owed damage),
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  (a slot's one retained image; until it is built a window keeps a committed target and a spare,
  both of the retained class),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 (the crossings a shared value may make)
- **Sources:** `gfx-rs/wgpu@v31.0.1`; Skia `chrome/m161`; `flutter/flutter@3.50.1`;
  `zed-industries/gpui@72729192`; `linebender/vello@v0.12.1`; Android `ComponentCallbacks2`;
  cited inline

## Context and problem statement

What held memory in `flui-engine`, at `00d5190a92`:

| Fact | Evidence |
|---|---|
| About 25 caches, pools and atlases each enforced their own byte or count limit, at insert or at the end of a frame, and nothing summed them: the recording cache 64 MiB, the buffer pool 64 MiB, the layer texture pool's idle budget 64 MiB, the path cache 16 MiB, the 3D mesh cache 64 MiB, the image cache with up to 4 atlas pages, glyph pages up to 4096² | `record/cache.rs:51`, `resources/buffer_pool.rs:45`, `resources/texture_pool.rs:13,17`, `record/path_cache.rs:34,589`, `scene3d/resources.rs:16-38`, `resources/texture_cache.rs:31`, `resources/glyph_atlas.rs:54` |
| Each holder aged its entries by its own frame counter: 120 frames for the texture pool, the path cache and the attachments, 60 for 3D attachments and materials; the recording cache evicted by bytes only | `resources/texture_pool.rs:17`, `record/path_cache.rs:31`, `scene3d/bindings.rs:15`, `scene3d/resources.rs:20` |
| The device's ledger admitted prepared resources against 256 MiB GPU and 128 MiB CPU; a window's retained target and its spare reserved through it, and so did the early-Z depth attachments; pools and caches were outside it | `device/domain.rs:1-2,11-57`, `frame/retained_target.rs` |
| `reclaim(Critical)` reached the painter and the blit, never a window's retained target or spare | `gpu_context.rs:964-971` |
| The end of a frame ran five maintenance passes: `end_frame_maintenance`, `settle_recording_cache`, the recording cache's `end_frame`, the texture pool's `end_frame`, and, when idle or when no window was shown, `reclaim_transient_pools` | `painter.rs:492,872,1282`, `record/cache.rs:552`, `resources/texture_pool.rs:353` |
| A frame reported the recording cache's bytes and nothing else about memory | `flui-foundation/src/raster_counters.rs:129` |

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
- **No cost on a warm frame** (ADR-0328), and no state two threads share that ADR-0323 §2 does not
  name.

## Considered options

1. Keep the per-holder constants and add the retained target to `reclaim(Critical)`.
2. Holders report their bytes when polled, one ceiling over everything, one end-of-frame pass.
3. Charge at insert: every entry a holder keeps carries a charge into one raster-thread ledger,
   one budget over what is kept for reuse, eviction asked of holders by one clock, at chunk
   boundaries and at the end of the frame.
4. Size each cache from the window, as Flutter's Skia path does (`w × h × 12 × 4`,
   `shell/common/shell.cc:1155-1160`), without a shared bound.

## Decision

Chosen option: 3, because a charge made where the bytes are made is counted once, and one clock
gives eviction a meaning across windows and runtimes.

### §1. The ledger and its classes

`resources::memory::MemoryLedger` is a plain value owned by `GpuResources`, so every painter,
whether a context's, a headless renderer's or a caller's, has one, and `GpuContext` stays `Send`
and not `Sync`. A charge is a `#[must_use]` token, `Charge`, made by
`MemoryLedger::charge(holder, class, bytes)` and handed back through `MemoryLedger::release`, or
through `MemoryLedger::retire(charge, serial)` when submitted work may still read its object: the
ledger keeps a retired charge in a list keyed by the `SubmissionSerial` the device domain tracks
and releases it in `MemoryLedger::sweep(completed)`, which the painter runs at each draw's start,
after each poll of the device and before a report reads the ledger. A `Charge` is not released on
drop: dropping its object does not end the GPU's use of it. A holder whose bytes follow from its
own entries keeps one `HeldBytes` charge per class and sets it in `MemoryHolder::settle`.

Each charge has one class:

- **Pinned:** what the open frame reads, the layer textures the pool lends it, and what every
  frame binds, the glyph atlas's pages at their first size.
- **Cache:** what a later frame reuses and could rebuild: recordings, paths, images, the glyph
  pages' growth past their first size, colour LUTs, 3D meshes.
- **Transient:** what only saves an allocation: the buffer and uniform pools, the layer texture
  pool's idle textures, the early-Z depth attachments, the 3D scenes' attachments.
- **Retained:** a window's committed target and its spare, charged by the slot's `RetainedTarget`
  through the painter's ledger when it makes them. ADR-0464's single retained image is not built
  yet; when it is, it is the one image of this class.

`flui_foundation::MemoryHolderKind` names the twelve holders, and each charge names one. The
device domain's ledger counts prepared objects and admits submissions; its byte fields went, so
a retained target is charged once, to `RetainedImages`. A frame's `DrawItem` metadata and the
segment pool are CPU scratch, outside the ledger, and released under `Critical`.

The ledger is the raster thread's. The other form weighed kept its totals in atomics that wgpu's
`on_submitted_work_done` callback, on the thread that polls the device, decrements when a
submission completes. Those totals would be state two threads share for a crossing ADR-0323 §2
does not name, and the "Current forms" row for owner-thread state rules atomics out for it; the
serial list costs one comparison per retired charge at a sweep.

### §2. The clock

The ledger keeps a `DrawTick` that only increases. `RasterBackend::begin_turn` opens each turn of
the executor, and the first frame of the turn that a `GpuContext` draws advances the tick, so the
windows one turn draws share a tick and two windows age an entry as fast as one. A context no
executor drives, a headless capture and a caller's painter (`FramePainter::begin_frame`) advance
it per frame. Every entry records the tick of its last use; holders' frame counters went. Ages
are counted in ticks: 120 for the layer texture pool's idle textures, the uniform ring and the
path cache, 60 for the 3D scenes' attachments; the other holders keep their entries until the
budget or pressure needs them. An entry used at the current tick is never evicted by the budget.
Nothing ages while nothing draws: a context whose windows stop drawing releases through the
executor's idle timer (`executor/idle.rs`).

A window frame that ends before its content (no damage, occluded, refused) never reaches
`FramePainter::finish_frame`; `GpuContext::draw_window` runs the memory pass for it, so it ages
the entries as a drawn frame does. A hidden window's frame does not reach the backend at all
(`Undrawn::Hidden`); the frames other windows draw and the idle release age what it left.

### §3. The budget and one eviction order

The budget bounds the cache and transient classes; pinned and retained bytes are outside it and
reported, as Skia keeps a surface outside its resource budget. The budget is the larger of
256 MiB (Skia's default, `GrResourceCache.h:91`, `graphite/ContextOptions.h:130-133`) and
`w × h × b × 12` summed over the shown windows, `b` the bytes per pixel of each window's target
format, unless the application sets one through `GpuContext::set_memory_budget` or
`HeadlessRenderer::set_memory_budget`. The value lives on the context, so every painter it builds,
the one after a panicked frame and the one on a rebuilt or adopted device included, takes it.

A charge never evicts. Eviction is run by the painter, which owns every holder, where no holder is
mid-change: in the frame's pass (§4), and at each chunk boundary for the path cache, the one
holder a frame's recording grows without bound; the entries it drew are copied into the frame's
batches, so even the open frame's can go there, least recently used first. Eviction takes one
order, `memory::evict_to`: transient before cache, oldest tick first, never an entry used at the
current tick. It asks each holder, through `MemoryHolder`, for its oldest entry and to
`evict_oldest(ledger, class, before, need)`, which answers `Evicted { bytes, invalidates }`; a
holder that answers no bytes is skipped for the rest of the order, and the order ends when the
budget holds or no holder has an older entry. An atlas evicts by page: the glyph atlas resets
whole, only once it grew past its first pages, and the image atlas's pages go with their last
entry.

An eviction that changes texels a kept recording may sample (an image, a glyph page) answers
`invalidates`, and the pass advances the recording cache's epoch, which drops every kept
recording, and syncs the replay's image bind groups to the texture cache's bind-group epoch, so no
binding keeps an evicted texture alive. **Not built yet:** every image entry and glyph slot
carries a `Generation` that changes whenever its texels can change (eviction, a re-placement by
the atlas's own LRU, an atlas reset; a glyph page that grows keeps every slot's texels); a
recording stores the generation of each image and glyph it names, and a splice checks each
against its holder: all present at the same generation, the recording is spliced and each entry
is marked used at the current tick; otherwise it records again. The replay's image bind groups
are keyed by key and generation. That form replaces the epoch, and an animated image then no
longer empties the recording cache each frame ([gaps](../gaps.md#accepted-adr-sections-not-built-yet)).

Two other forms of invalidation were weighed: a reverse index from each key to the recordings
that name it, which misses the slots an atlas evicts in its own allocation path and pushes a
change into a holder that may be mid-change; and a lease a recording holds on its slots, as an
external texture's draw does (`resources/external_textures.rs:134`), which would keep every kept
recording's images from eviction. Skia checks an atlas location's plot generation when a cached
draw is reused (`GrAtlasManager::hasGlyph`, `GrDrawOpAtlas.cpp:137-142`, chrome/m161), the form
chosen here.

Count bounds stay where they bound a lookup rather than memory: the path cache's 512 entries, 256
3D meshes, 32 colour LUTs, the two early-Z attachments and the image atlas's four pages.

### §4. One pass, and pressure

`FramePainter::finish_frame` ends every painter frame: it rewinds the buffer and uniform pools,
ends the layer pool's loans and runs `FramePainter::memory_pass`, so a context, a headless
renderer and a caller's painter share it. The pass repacks a full image atlas, settles every
holder's charges, evicts what is past its age (`memory::evict_aged`) and then evicts to the budget.
It replaced `end_frame_maintenance`, `settle_recording_cache`, the holders' own `end_frame` and
`reclaim`, `reclaim_transient_pools` and `ReclaimMode`. A reclaim is the same eviction with a
target:

| Request | Frees |
|---|---|
| idle release, no window shown (`RasterBackend::reclaim_transient`) | the transient class (`memory::evict_class`), the replay's held textures, batch and segment scratch |
| `Moderate` | the transient class, and the cache class down to half the budget, oldest first, what the last draw used kept |
| `Critical` | the transient and cache classes whole, the glyph atlas reset, fragment programs, scratch; each shown window's spare and both images of each hidden window |

A shown window keeps its committed target under `Critical`: it is what the screen shows, and
dropping it would make the next frame allocate the largest object the window holds while the
system is shortest of memory. A window whose target goes (hidden, `Critical`, a rebuild) owes a
full repaint in its `DamageTracker`. A detached window hands its images' charges to the ledger
before its target drops.

The multisample attachment of today's 2D pass is a texture the layer pool lends the frame, pinned
while lent and transient when idle. ADR-0454 §3's attachment cache is not built; when it is, it
charges each attachment through this ledger as a transient holder and keeps no byte bound of its
own.

### §5. Report

`flui_foundation::EngineMemory` is one snapshot: pinned, cache, transient and retained bytes, the
budget, and bytes by `MemoryHolderKind`. `RasterCounters::memory` carries the snapshot a frame's
report takes, and folding two counters keeps the later snapshot. `GpuContext::memory()` and
`HeadlessRenderer::memory()` read the ledger at any time, after a reclaim included, which a
frame's report cannot show: it is taken after the next frame filled the caches again.
`RasterCounters::recording_cache_bytes` went.

### Consequences

- Good, because every byte the engine keeps is charged once, where it is made, and one clock and
  one order decide what goes.
- Good, because `Critical` frees every byte a frame can rebuild while the visible frame stays.
- Bad, because the ledger counts what the engine asked for, not what the driver holds.
- Bad, because until the generations of §3 are built, an image eviction drops every kept
  recording, shapes' and text's included.
- Bad, because pinned and retained bytes are unbounded by design: many large windows hold their
  targets.
- Neutral, because a charge is an add on insert and a subtract on release, and a holder settles
  its charge once per pass.

### Confirmation

- `memory::tests`: `eviction_takes_transient_before_cache_and_the_oldest_first`,
  `eviction_never_takes_an_entry_the_current_draw_used`,
  `a_holder_that_evicts_nothing_leaves_the_order_to_the_others`,
  `a_pressure_class_eviction_takes_the_current_draws_entries_too`,
  `a_retired_charge_stays_counted_until_its_submission_completes` and
  `the_budget_is_the_applications_or_the_larger_of_the_floor_and_the_windows`.
- A charge lives as long as the memory: `a_dropped_target_keeps_its_charge_until_its_submissions_retire`
  and `an_early_z_attachment_stays_charged_while_it_sits_in_its_lru`; a 4K `Rgba16Float` window's
  target and spare are admitted above the old 256 MiB prepared cap
  (`a_4k_rgba16float_window_is_admitted_above_the_old_256_mib_prepared_cap`).
- The clock: `the_slots_one_turn_draws_share_one_draw_tick` and
  `a_window_whose_frames_end_with_no_damage_still_ages_its_entries`.
- The budget inside a frame: `a_frame_of_ten_thousand_distinct_paths_holds_the_budget_at_each_chunk_boundary`;
  across painters: `a_device_rebuild_keeps_the_applications_memory_budget`.
- Pressure: `critical_is_read_from_the_ledger_not_from_the_next_frames_counters`,
  `moderate_leaves_the_cache_at_most_half_the_budget`,
  `critical_keeps_a_shown_windows_image_and_drops_its_spare`,
  `a_detached_window_takes_its_retained_images_out_of_the_ledger`,
  `pressure_releases_every_free_buffer_at_either_level`, `trim_evicts_image_textures_by_level`,
  and the idle release keeps recordings, glyphs, images and pipelines
  (`an_idle_reclaim_empties_the_transient_pools_and_the_next_frame_replays`).
- Bindings: `an_evicted_images_bind_group_does_not_keep_its_texture_alive`; float images at their
  own size: `a_float_image_is_charged_at_eight_bytes_a_pixel`.
- The glyph atlas: its first pages pinned and its growth freed whole only after a draw that used
  none of its glyphs (`a_grown_page_is_freed_whole_only_after_a_draw_that_uses_none_of_its_glyphs`),
  its own frame counter closed by each frame's pass
  (`a_window_frame_that_presents_twice_closes_an_atlas_frame_per_pass`).
- `rg` finds none of `DEFAULT_IDLE_BUDGET_BYTES`, `DEFAULT_BUDGET_BYTES`, `MAX_MESH_CACHE_BYTES`,
  `end_frame_maintenance`, `settle_recording_cache`, `reclaim_transient_pools`, `ReclaimMode` or
  `recording_cache_bytes` in `crates/`.
- Not confirmed yet: a warm frame's count of texture and bind-group creations, which `GpuWork`
  does not count, and the ledger's total against wgpu's `counters` feature
  ([gaps](../gaps.md#accepted-adr-sections-not-built-yet)).

## Pros and cons of the options

### 1. Constants plus the retained target

- Good, because it is a few lines.
- Bad, because the total stays the sum of constants nobody chose together, and eviction keeps
  five orders on five clocks.

### 2. Polled holders, one pass

- Good, because holders keep their structure.
- Bad, because a ceiling checked at the end of a frame does not bound the frame's peak, and
  nothing orders one holder's entries against another's.

### 3. Charge at insert, one clock

- Good, because the count is made where the bytes are, once, and Skia's caches charge the same
  way (`fBudgetedBytes` added on insert and subtracted on purge, `graphite/ResourceCache.cpp`).
- Bad, because every holder answers `MemoryHolder`, and an atlas can free only whole pages.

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
