# ADR-0461: flui-engine's memory has one ledger, one ceiling and one maintenance pass

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Revised:** 2026-12-26: the attachments one pass alone touches, those of a 3D scene and early-Z's depth included, are one
  holder's
  ([ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md) §2); §1 to §4 say so
- **Superseded-by:** [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  for a window's candidate and spare in §1 and §4 only: a shown window holds one retained image
  (ADR-0464 §1), with no spare to drop or hold under pressure;
  [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)
  for the pinned class of the glyph pages in §1, and the eviction and the generations of glyphs and
  the epoch a new font source advances in §3 only: the pages are cache whole and get smaller by moving
  tiles, a tile, not a glyph, carries the generation, and each font source has an epoch;
  [ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md)
  for the blitter's pipelines a frame out of memory frees in §4 only: a pipeline stays until its device
  goes.
- **Supersedes:**
  - [ADR-0100](ADR-0100-prepared-gpu-work-and-retained-frame-commit.md) for its byte quotas only:
    the GPU bytes of the listed prepared resources, the 128 MiB of CPU bookkeeping bytes and the
    committed-plus-candidate footprint check. Its object and submission counts stand; ADR-0464
    supersedes the candidate and its commit.
  - [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
    §3 for the attachment cache's own byte bound and its refusal by that bound only: the cache is a
    holder of this ledger, and the hard limit of §3 here is what refuses an attachment.
  - [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1's
    clause "An atlas entry ages by queue submission" for the image cache only: an image entry
    ages by this ledger's draw tick (§2), and only the current turn's entries are immune (§3).
- **Related:** [ADR-0237](ADR-0237-window-state-and-host-notices.md) decision 9 (pressure reaches
  every receiver: kept; this record says what the engine's receiver frees),
  [ADR-0328](ADR-0328-a-frame-s-scratch-memory-comes-from-the-owner-s-frame-arena.md) (no
  allocation on a warm frame), [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md)
  (rows: the replay's reclaim keeps its scratch release, and its pools are holders here),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (an out-of-memory frame gives back memory through §4's order; the slot's `DamageTracker` owns
  owed damage),
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  (a slot's one retained image, replacing the candidate and spare in §1 and §4),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 (the crossings a shared value may make)
- **Revised:** 2026-12-23: the clip masks of the last draws are a cache too, of eight draws (§1, §2,
  [ADR-0499](ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md) §6);
  2026-12-24: §6, what a device takes before a frame asks;
  2026-12-25: §3, the floor of the budget follows the kind of the device;
  2026-12-25: §4, a pooled texture goes back as its handle drops
- **Sources:** `gfx-rs/wgpu@v31.0.1`; Skia `chrome/m161`; `flutter/flutter@3.50.1`;
  `zed-industries/gpui@72729192`; `linebender/vello@v0.12.1`; Android `ComponentCallbacks2`
  (<https://developer.android.com/reference/android/content/ComponentCallbacks2>) and AOSP HWUI
  `libs/hwui/renderthread/CacheManager.cpp`; cited inline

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

Each host turns its system's notice into a pressure level; §4 lists them. `Critical` can arrive
while a window is shown: Android's `RUNNING_CRITICAL`, iOS's memory warning, Windows's low-memory
event and a Linux full stall all name an application in front.

The question: who owns the engine's memory, what bounds it, and what does pressure free?

## Decision drivers

- **Every byte counted once,** by the holder that owns it, including targets and attachments.
- **A bound on what is kept for reuse,** inside a frame as well as at its end; what the open frame
  needs is refused only past a hard limit, with a typed error, and otherwise reported.
- **One eviction order** across holders, on one clock.
- **Every queue and cache bounded:** a degenerate or hostile scene meets a typed refusal, not a
  driver's out-of-memory, which some backends answer by losing the device (ADR-0460).
- **Eviction keeps what depends on it correct:** a recording never samples an evicted slot.
- **Pressure frees what it says,** and never what the visible frame stands on.
- **No cost on a warm frame** (ADR-0328), and no state two threads share that ADR-0323 §2 does not
  name.

## Considered options

1. Keep the per-holder constants and add the retained target to `reclaim(Critical)`.
2. Holders compute their bytes when polled, one ceiling over everything, one end-of-frame pass.
3. Charge at insert: every holder changes its count where it makes or evicts an entry, one
   raster-thread ledger reads the counts, one budget over every class, eviction asked of holders
   by one clock, at chunk boundaries and at the end of the turn.
4. Size each cache from the window, as Flutter's Skia path does (`w × h × 12 × 4`,
   `shell/common/shell.cc:1155-1160`), without a shared bound.
5. Option 3 with two budgets, one for CPU-resident bytes (recordings, paths) and one for
   GPU-resident bytes (textures, buffers), as the device's ledger bounded them before.
6. Option 3 on a wall clock: an entry ages by the time since its last use, as Skia's
   `purgeResourcesNotUsedSince` and Flutter's 15 s clean-up do.

## Decision

Chosen option: 3, because a count changed where the bytes are made or dropped is counted once and
is current before every chunk is recorded, and one clock gives eviction a meaning across windows and
runtimes.

### §1. The ledger and its classes

`resources::memory::MemoryLedger` is a plain value owned by `GpuResources`, so every painter,
whether a context's, a headless renderer's or a caller's, has one, and `GpuContext` stays `Send`
and not `Sync`.

A holder the painter owns keeps a running count of its bytes by class, added where it makes an
entry and subtracted where it evicts or drops one, and hands it over through
`MemoryHolder::report` whenever the ledger reads its holders (`MemoryLedger::read`: at each chunk
boundary, in the pass, and when a report or `memory()` reads it). An object a holder drops, by
eviction, by its own LRU at insert or by a full pool, goes into the holder's `DroppedBytes`, and
the report retires those bytes until the last submission the device domain has made completes:
submitted work may still read the object, so its bytes stay counted until then.

What a holder outside the painter keeps (a window's retained images, the offscreen slots'
targets) is a `#[must_use]` token, `Charge`, made by `MemoryLedger::charge(holder, class, bytes)`
and handed back through `MemoryLedger::release`, or through `MemoryLedger::retire(charge, serial)`
when submitted work may still read its object. The ledger keeps a retired charge in a list keyed
by the `SubmissionSerial` the device domain tracks and releases it in
`MemoryLedger::sweep(completed, submitted)`, which the painter runs at each draw's start, after
each poll of the device, before an eviction and before a report reads the ledger. A `Charge` is
not released on drop: dropping its object does not end the GPU's use of it. A window's candidate
image lends its charge to the `RetainedTarget` while the frame is drawn, so a frame that fails or
unwinds leaves the charge where the next settle retires it.

A painter a panic tears down hands on `MemoryLedger::survivor`: its charges, the windows'
included, and what its holders last reported, retired until the last submission completes. The
context keeps that ledger and sweeps it until the next painter takes it over.

Each charge has one class:

- **Pinned:** what the open frame reads, the layer textures the pool lends it, and what every
  frame binds, the glyph atlas's pages at their first size.
- **Cache:** what a later frame reuses and could rebuild: recordings, paths, images, the glyph
  pages' growth past their first size, colour LUTs, 3D meshes and environment maps, the still 3D scenes' images each
  window keeps (ADR-0473), the clip masks of the last draws (ADR-0499 §6).
- **Transient:** what only saves an allocation: the buffer and uniform pools, the gradient-stop
  ramp texture, the layer texture pool's idle textures, the 3D
  scenes' shadow atlases and the targets a later pass of a scene reads, and the idle attachments one pass alone touches.
- **Retained:** a window's committed target and its spare, charged by the slot's `RetainedTarget`
  through the painter's ledger when it makes them, and the offscreen slots' targets.

`flui_foundation::MemoryHolderKind` names the fourteen holders, and each count and charge names
one. The device domain counts prepared objects and admits submissions; it counts no bytes, so a
retained target is charged once, to `RetainedImages`. A frame's `DrawItem` metadata and the
segment pool are CPU scratch, outside the ledger, and released under `Critical`
([gaps](../gaps.md#accepted-adr-sections-not-built-yet)).

The ledger is the raster thread's. It reads the completed serial from
`DeviceDomain::completed_submission`, whose submission bookkeeping already crosses from the
thread that polls the device under the domain's lock (ADR-0100), and adds no state of its own
that two threads share. The other form weighed kept the byte totals themselves in atomics that
wgpu's `on_submitted_work_done` callback decrements when a submission completes: a second
crossing ADR-0323 §2 does not name, which the "Current forms" row for owner-thread state rules
out; the serial list costs one comparison per retired charge at a sweep.

### §2. The clock

The ledger keeps a `DrawTick` that only increases. `RasterBackend::begin_turn` opens each turn of
the executor and `RasterBackend::end_turn` closes it; the first frame of the turn that a
`GpuContext` draws advances the tick, so the windows one turn draws share a tick and two windows
age an entry as fast as one. A draw outside a turn (an immediate render, a context no executor
drives), a headless capture and a caller's painter (`FramePainter::begin_frame`) advance it per
frame. Every entry records the tick of its last use; holders' frame counters went. A painter
built in the middle of a turn, after a panicked one, stamps its entries with the ledger's tick
(`FramePainter::begin_draw_at`), not with a tick of its own.

Ages are counted in ticks: 120 for the layer texture pool's idle textures, the idle attachments one pass
alone touches, the uniform ring and the path cache, 60 for the shadow atlases and the targets a later
pass of a 3D scene reads, 8 for the clip masks, which a clip that moves makes anew in every draw; the
other holders keep their entries until the budget or pressure needs them. An age bounds how long an
entry no frame uses outlives its last use while the screen keeps drawing: 120 turns is two seconds at
60 Hz, long enough for a scroll
or a transition to come back to what it left. It is the figure the holders used before; no
measurement has set it. The targets a later pass of a 3D scene reads age at half that because each is the
size of a window and a resize leaves the old size unused for good. The attachments one pass alone touches are as large and
keep the longer age of the 2D passes they also serve: a size a resize left is held for 120 draws, unless the budget
needs the room. An entry used at the current tick is
never evicted by the budget. Nothing ages while nothing draws: a context whose windows stop
drawing releases through the executor's idle timer (`executor/idle.rs`).

A wall clock (option 6) was weighed: Skia purges resources not used since a time
(`GrDirectContext::purgeResourcesNotUsedSince`) and Flutter cleans up after 15 s unused
(`shell/common/rasterizer.cc:52,737`). An age in draws was kept because what an entry costs is
the room a later draw needs, and draws are what ask for room: a window drawing at 120 Hz turns its
caches over twice as fast as one at 60 Hz and frees idle entries in step, and a stalled or hidden
application, which asks for nothing, loses nothing to the clock. The idle timer is the wall clock
for the case with no draws, and tests drive ticks without a clock. The cost: the same 120 is one
second at 120 Hz and four at 30 Hz.

A window frame that ends before its content (no damage, occluded, refused) never reaches
`FramePainter::finish_frame`; `GpuContext::draw_slot` closes its frame's memory for it, so it
ages the entries as a drawn frame does. A hidden window's frame does not reach the backend at all
(`Undrawn::Hidden`); the frames other windows draw and the idle release age what it left.

### §3. The budget and one eviction order

The budget bounds every class: pinned, cache, transient and retained bytes all count toward it,
and eviction takes only what can be built again, the cache and transient classes. Pinned and
retained bytes therefore leave the caches less room, as Skia's graphite cache counts every
budgeted resource in `fBudgetedBytes` at insert and purges purgeable ones while it is over
(`graphite/ResourceCache.cpp:176-183`, `purgeAsNeeded`), saveLayer textures, the counterpart of
the layer textures a frame is lent, included. The budget is the larger of the floor of the
device's kind and `w × h × b × 12` summed over the shown windows, `b` the bytes per pixel of each
window's target format, unless the application sets one through `AppConfig::memory_budget`,
`GpuContext::set_memory_budget` or
`HeadlessRenderer::set_memory_budget`. The value lives on the context, so every painter it builds,
the one after a panicked frame and the one on a rebuilt or adopted device included, takes it. The
shown windows' share is refreshed whenever a window is shown, hidden, resized, attached or
detached, not only at the next draw.

The floor (`BudgetFloor`) is what the device can spare whatever its windows show: 256 MiB, Skia's
default (`GrResourceCache.h:91`, `graphite/ContextOptions.h:130-133`), on a GPU inside a computer's
memory and wherever the driver does not say, a browser included; 512 MiB on a card with memory of
its own; 128 MiB in an Android or iOS application, where every application lives in one memory and
HWUI keeps to twelve images of the screen, 119 MiB of 1080x2400 (`CacheManager.cpp`). The size of
the memory itself is not read: wgpu does not tell it, and asking Vulkan, DXGI and Metal through
wgpu's hal takes three `unsafe` reads, of which DXGI's needs the adapter that an adopted device
does not bring, to choose a number that no source ties to that size.

A draw that cannot meet the budget without the entries it uses runs over it: what the open frame
needs is not refused below the hard limit (`HARD_LIMIT_BUDGETS`, four), and the frame's
report carries the most it held past the budget (`EngineMemory::overrun`). Past the hard limit
`MemoryLedger::admit` refuses with `Error::PreparedResourceLimit`, naming the resource, the bytes
asked for and the limit; `GpuResources::admit_foreground_target` asks it for a frame's foreground
attachments, and `TextureCache` asks it before creating an image texture or atlas page. Four
budgets the windows derive are 1 GiB at the least, room for a frame's pinned peak over several 4K
`Rgba16Float` windows (63 MiB an image), and a bound that keeps a degenerate frame from the driver's
out-of-memory, which is a lost device on some backends (ADR-0460) where a typed refusal fails one
frame. The kind of the device does not move the limit, which counts 256 MiB for the floor on every
one: a card may keep more between frames, and one frame may ask for the same on any device.

One budget covers CPU-resident caches (recordings and paths) and GPU-resident buffers and textures,
each in the bytes the engine asked for; CPU staging mirrors such as glyph shadows and uniform
staging sit outside it.
Two budgets (option 5), as the device's ledger kept them, were weighed: on the unified memory of
phones, Apple silicon and integrated GPUs both are the same pool, every host's pressure notice
names no space, and two budgets would need the order to rank an entry against two totals. The
cost is on a discrete GPU: when video memory is what runs short, the order can evict a CPU
recording that frees none of it.

A count never evicts. Eviction is run by the painter, which owns every holder, where no holder is
mid-change: in the turn's pass (§4), and before each list a frame records, a chunk's or a picture layer's
(`FramePainter::hold_budget`), since recording is where its paths and recordings grow; a chunk
replayed from the recording cache makes no entry and reads no holder. Eviction takes one order, `memory::evict_to`, across every holder: transient before cache, oldest tick
first, never an entry used at the current tick, so a chunk takes what earlier draws
left, from whichever holder holds it, and never what the open frame drew or will reuse. It asks
each holder, through `MemoryHolder`, for its oldest entry and to `evict_oldest(class, before,
need)`, which answers `Evicted { bytes }`; a holder that answers no bytes is skipped
for the rest of the order, and the order ends when the budget holds or no holder has an older
entry. An atlas evicts by page: the glyph atlas resets whole, only once it grew past its first
pages, and the image atlas's pages go with their last entry.

An eviction tells no other holder. Every image entry, image atlas page and glyph slot carries a
`Generation` (`resources/generation.rs`), minted when it is placed, so it changes whenever its
texels can change: an eviction, a repack of the image atlas, a re-placement by the glyph atlas's
own LRU, a glyph atlas reset; a glyph page that grows keeps every slot's texels and generation.
A recording stores the generation of each image and glyph it names, and a splice checks each
against its holder (`TextureCache::retain`, `GlyphAtlas::retain`, which answers for all of a
recording's glyphs at once while no glyph page can evict, ADR-0480): all present at the same
generation, the recording is spliced and each entry is marked used at the current tick;
otherwise it records again. An eviction leaves the recording cache's epoch, so an animated image
evicts only its own earlier frames and every other kept recording still splices; the epoch
advances only when the glyph atlas is replaced for a new font source and when a raster panic
drops the recordings. The replay's image bind groups are keyed by key and generation, an atlas
page's by the page's generation, and after each eviction the bindings whose placement went are
dropped (`FramePainter::follow_eviction`), so no binding keeps an evicted texture alive.

Two other forms of invalidation were weighed: a reverse index from each key to the recordings
that name it, which misses the slots an atlas evicts in its own allocation path and pushes a
change into a holder that may be mid-change; and a lease a recording holds on its slots, as an
external texture's draw does (`resources/external_textures.rs:134`), which would keep every kept
recording's images from eviction. Skia's atlas, at chrome/m161, does both of the generation's
halves and one of those: `GrAtlasManager::hasGlyph` (`text/GrAtlasManager.cpp:52-54`) checks a
glyph's plot locator through `hasID`, whose generation is the plot's, a region many glyphs share,
when a cached draw is reused; and `GrDrawOpAtlas::processEviction`
(`GrDrawOpAtlas.cpp:137-143`) calls the eviction callbacks registered with it and advances an
atlas-wide generation. The generation here is per entry, so an eviction of one glyph does not
miss the draws of its neighbours, and no callback runs inside a holder's eviction.

Count bounds stay where they bound a lookup rather than memory: the path cache's 4096 entries, 256
3D meshes, 32 colour LUTs and the image atlas's four pages.

### §4. One pass, and pressure

`FramePainter::finish_frame` ends every painter frame: it rewinds the buffer and uniform pools,
ends the attachments of its passes and closes the frame's memory (`FramePainter::end_frame_memory`).
A pooled texture is lent until its handle drops, on whatever exit of the frame (`PooledTexture`). In
an executor's turn the memory pass waits for `end_turn`, after every window of the turn has drawn,
so no window's pass evicts the entries a window the turn has not drawn yet is about to use;
outside a turn, and for a headless renderer or a caller's painter, it runs at the frame's end. The
pass repacks a full image atlas, evicts what is past its age (`memory::evict_aged`), then evicts to
the budget, and notes what stays over it. It replaced `end_frame_maintenance`,
`settle_recording_cache`, the holders' own `end_frame` and `reclaim`, `reclaim_transient_pools`
and `ReclaimMode`. A reclaim is the same order with a target:

| Request | Frees |
|---|---|
| idle release, no window drew for a while (`RasterBackend::reclaim_transient`) | the transient class (`memory::evict_class`), the replay's held textures, batch and segment scratch; while a `Critical` notice holds, each window's spare |
| `Moderate` | the transient class, and the cache class down to half the budget, oldest first, what the last draw used kept; ends a `Critical` notice's hold |
| `Critical` | the transient and cache classes whole, the glyph atlas reset, the pipelines of fragment programs nobody registered (a registered program's stay, ADR-0456 §1), scratch; each shown window's spare once, and a hold on the spares until a `Moderate` notice or until 120 draws (`IDLE_EVICTION_DRAWS`, the transient class's age) pass with no new `Critical` |
| a frame out of GPU memory (ADR-0460) | what `Critical` frees through the same order, each window's spare once; no hold |

A shown window keeps its committed target under `Critical`: it is what the screen shows, and
dropping it would make the next frame allocate the largest object the window holds while the
system is shortest of memory. Its spare goes once. A window that draws on makes one candidate and
keeps it as the spare again at the commit, since a candidate is never the committed image
(ADR-0100) and one made anew each frame would trade the spare's bytes for an allocation a frame.
While the notice holds, the idle release, which runs once no window has drawn for a while, drops
the spares again, so a window that stopped drawing holds one image. A hidden window holds neither:
hiding releases both. A detached window hands its images' charges to the ledger before its target
drops.

Each host turns its system's notice into a level:

| Host | Notice | Level |
|---|---|---|
| Android | `onTrimMemory`: `RUNNING_MODERATE`, `RUNNING_LOW` | `Moderate` |
| Android | `onTrimMemory`: `RUNNING_CRITICAL`, `BACKGROUND`, `MODERATE`, `COMPLETE`; `onLowMemory` | `Critical` |
| iOS | `didReceiveMemoryWarning` | `Critical` |
| macOS | the dispatch memory-pressure source: `warn`, `critical` | `Moderate`, `Critical` |
| Windows | the low-memory resource notification | `Critical` |
| Linux | `/proc/pressure/memory` triggers: some stall, full stall | `Moderate`, `Critical` |
| Web | none | none |
| headless | `HeadlessRenderer::reclaim`, called by its owner | either |

Android's `BACKGROUND` is `Critical`: `ComponentCallbacks2` says the process is then on the list
the system kills from and should release what it can rebuild quickly, from API level 34 it is the
only pressure level an application is sent, and AOSP's HWUI frees every GPU resource at that level
(`libs/hwui/renderthread/CacheManager.cpp`, `trimMemory`). The hosts that send only `Critical`
send no `Moderate` to end its hold, so the hold also ends once 120 draws pass with no new
`Critical`.

ADR-0454 §3's attachment cache (`resources/pass_attachments.rs`) is the holder of the attachments one pass
alone touches, of the 2D passes and of the 3D scenes: it charges each attachment through this ledger, pinned while
the open frame holds it and transient when idle, keeps no byte bound of its own, and downgrades a
pass, or a scene, whose attachments, or whose scratches beside them
([ADR-0551](ADR-0551-what-four-samples-cost-a-pass-is-admitted-whole-and-a-refusal-costs-it-its-samples.md)),
the hard limit refuses. The boxes of an early-Z pass have another route, the
ordered one, so its depth is memory the frame can do without (`MemoryLedger::admit_spare`): it is taken where it fits
beside the rest and the depths taken so before it, and the frame that makes it is not weighed with it, so nothing that
frame asks for later is refused on its account. A frame can pass the hard limit by such depths. From the next reading
on they are memory the engine holds, as any other attachment is
(`pass_attachments_are_shared_aged_and_bounded`, `an_attachment_to_spare_takes_no_room_of_the_frame`,
`a_granted_early_z_depth_refuses_no_later_pass`). The targets a later pass of a 3D scene reads are counted and not
admitted, so such a scene can pass the hard limit
([ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md) §2).

### §5. Report

`flui_foundation::EngineMemory` is one snapshot: pinned, cache, transient and retained bytes, the
budget, the overrun, and bytes by `MemoryHolderKind`. `RasterCounters::memory` carries the
snapshot a frame's report takes; a frame that drew nothing (skipped, not shown) carries the
ledger's snapshot as well, and folding two counters keeps the later snapshot unless the later one
carries none, so a fold never publishes zeros. The `flui.frame` trace event names each holder's
bytes (`memory_<holder>_bytes`, the holder's `MemoryHolderKind::name`) and the overrun, and the
devtools capture and timeline read them back. `GpuContext::memory()` and
`HeadlessRenderer::memory()` read the ledger at any time, after a reclaim included, which a
frame's report cannot show: it is taken after the next frame filled the caches again.
`RasterCounters::recording_cache_bytes` went.

### §6. What a device takes before a frame asks

The ledger counts what the engine asks for. A Direct3D 12 or Vulkan device takes more than that ahead, by two numbers
of the request for it, the same for a window and for a capture.

**Memory comes in blocks**, a run of them for each kind of memory the device tells apart. The first block of a run holds
32 MiB, 16 MiB of memory the processor writes or reads, and each after it twice the one before, up to 256 and 128 MiB
(`memory_blocks`). An allocation larger than the block to come has one of its own, which goes with it. A program with a
gradient, a rounded clip and text, 1280 by 720 on Direct3D 12, by the first block (2026-12-24, medians of four runs):

| First block | UHD 770, before the first frame | after the warm-up | RTX 3070 Ti, before | after |
|---|---|---|---|---|
| 128 MiB, wgpu's `Performance`, a million descriptors | 321 MiB | 461 MiB | 321 MiB | 494 MiB |
| 128 MiB | 275 | 415 | 299 | 474 |
| **32 MiB** | **122** | **222** | **154** | **284** |
| 8 MiB | 87 | 190 | 121 | 254 |

The table is of one build that differs in these two numbers alone. With layouts made as pipelines ask for them
([ADR-0513](ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md) §1) and what
naga read of the shaders let go
([ADR-0519](ADR-0519-on-direct3d-12-the-engine-compiles-its-shaders-itself-and-keeps-their-bytecode-between-runs.md)),
the program holds 209 MiB on the UHD and 266 on the RTX.

A window that changes its size asks for its targets anew at every frame. A capture of such frames, from 1280 by 720 to
1875 by 1077, takes 2.6 ms a frame on the RTX with a first block of 128 or of 32 MiB, and 3.5 ms with one of 8, which
their four-sample target does not fit in; the UHD takes 8.3 to 8.4 ms with each. So the first block is one that such a
target fits in, and no larger. The four-sample target of a larger window is past the first block (56 MiB at 2560 by
1440) and fits the second or the third; its resizing was not timed, nor was any on Vulkan. wgpu's `MemoryUsage`, which
Iced asks for, begins at 8 MiB and stops at 64.

**Direct3D 12 takes the room of every descriptor** as the device is created: `max_non_sampler_bindings`, a million by
default, 32 or 64 bytes each. The engine asks for four for each of the 65 536 objects its domain prepares at most
(`MAX_BOUND_RESOURCES`). wgpu loses the device that runs out of them, so what a draw binds for itself is admitted first:
a fill with a shader, a layer's filters and its composite, the shadow of a path, a card of a 3D scene, a clip mask. A
frame that would need more is refused by the domain. The widest group, of an application's program with its images,
holds seven descriptors and is admitted as two objects. The groups made for a texture (an image, a page of glyphs, the
levels of a mip chain) are a few for each, and the ledger bounds the textures' bytes.

### Consequences

- Good, because every byte the engine keeps is counted once, where it is made or dropped, and one
  clock and one order decide what goes.
- Good, because `Critical` frees every byte a frame can rebuild while the visible frame stays.
- Bad, because the ledger counts what the engine asked for, not what the driver holds.
- Bad, because a kept recording over an evicted image or glyph keeps its bytes until the order
  evicts it in turn: nothing removes it when its image goes, and its splice misses.
- Bad, because the hard limit refuses foreground attachments and image-cache texture creations,
  while a mask, a layer texture or a filter's scratch past it is still made, and the frame runs
  over and reports it.
- Bad, because a window that draws under `Critical` holds its spare again from the frame after
  the notice: the notice frees the spare's bytes only while the window is idle.
- Neutral, because a count is an add where an entry is made and a subtract where it goes, and the
  ledger reads the holders' counts before each chunk recorded and in each pass.

### Confirmation

- `memory::tests`: `eviction_takes_transient_before_cache_and_the_oldest_first`,
  `eviction_never_takes_an_entry_the_current_draw_used`,
  `a_holder_that_evicts_nothing_leaves_the_order_to_the_others`,
  `a_pressure_class_eviction_takes_the_current_draws_entries_too`,
  `a_retired_charge_stays_counted_until_its_submission_completes`,
  `the_budget_is_the_applications_or_the_larger_of_the_floor_and_the_windows`,
  `the_floor_of_the_budget_follows_the_kind_of_the_device`,
  `pinned_and_retained_bytes_leave_the_caches_less_room`,
  `an_evicted_gpu_object_stays_counted_until_its_submission_completes`,
  `the_survivor_of_a_panicked_painter_retires_what_its_holders_held` and
  `the_whole_past_the_hard_limit_refuses_the_frame`.
- A count lives as long as the memory: `a_dropped_target_keeps_its_charge_until_its_submissions_retire`,
  `pass_attachments_are_shared_aged_and_bounded` and
  `a_dropped_pool_texture_stays_counted_until_its_submission_completes`; a 4K `Rgba16Float`
  window's target and spare are admitted above the old 256 MiB prepared cap
  (`a_4k_rgba16float_window_is_admitted_above_the_old_256_mib_prepared_cap`), and a foreground
  target past the hard limit is refused (`a_foreground_target_past_the_hard_limit_refuses_the_frame`).
- Every exit releases: `a_candidate_dropped_without_a_commit_releases_its_charge` (a failed and
  an unwound frame) and `a_failed_or_unwound_frame_leaves_only_what_is_still_held` (a failure, a
  panic in the frame, a panic before it, a panic in the frame and in its cleanup).
- The clock: `the_slots_one_turn_draws_share_one_draw_tick`,
  `a_window_whose_frames_end_with_no_damage_still_ages_its_entries`,
  `a_turns_memory_pass_runs_once_every_slot_has_drawn` and `an_executor_turn_runs_the_memory_pass`.
- The budget inside a frame: `the_chunk_hold_evicts_earlier_draws_across_holders_and_keeps_the_frames_paths`
  and `a_frame_of_ten_thousand_distinct_paths_reports_what_it_held_past_the_budget`; across
  painters: `a_device_rebuild_keeps_the_applications_memory_budget` and
  `app_memory_budget_reaches_the_raster_backend_and_the_web_runners_request`; the windows' share
  and the offscreen targets: `the_window_budget_follows_a_hide_a_resize_and_a_detach` and
  `an_offscreen_slots_target_is_charged_until_it_detaches`.
- Pressure: `critical_is_read_from_the_ledger_not_from_the_next_frames_counters`,
  `moderate_leaves_the_cache_at_most_half_the_budget`,
  `critical_drops_a_shown_windows_spare_until_a_moderate_notice_or_a_quiet_horizon`,
  `a_window_drawing_under_critical_pressure_makes_one_candidate_not_one_a_frame`,
  `a_detached_window_takes_its_retained_images_out_of_the_ledger`,
  `pressure_releases_every_free_buffer_at_either_level`, `trim_evicts_image_textures_by_level`,
  the Android levels (`flui-native`'s `lifecycle::android` rule tests), and the idle release
  keeps recordings, glyphs, images and pipelines
  (`an_idle_reclaim_empties_the_transient_pools_and_the_next_frame_replays`).
- Bindings and recordings: `an_evicted_images_bind_group_does_not_keep_its_texture_alive`, which
  also holds that the eviction leaves the recording epoch;
  `image_bind_group_cache_shares_atlas_pages_and_keys_each_binding_by_generation`; an image
  animated for 60 frames over the budget keeps the other recordings
  (`an_image_animated_over_a_full_budget_keeps_the_other_recordings`, by the hits of every
  frame); a recording over an image placed again since, on the atlas over another image's texels
  and standalone, records again and draws it
  (`a_recording_over_an_image_placed_again_records_again_and_draws_it`), and a replayed draw of
  another placement takes no texture (`a_draw_of_another_placement_takes_no_texture`); a recording
  over glyphs is kept while their page grows and records again once their tile went or moved
  (`a_recording_is_kept_until_its_tile_goes_or_moves`,
  `a_text_recording_records_again_once_its_glyphs_were_evicted_or_placed_again`); the image no
  draw used longest goes first (`the_image_not_drawn_longest_is_evicted_first`), and an atlas page
  is charged, and its bind group goes with it
  (`an_atlas_page_is_in_the_accounting_and_its_binding_goes_with_it` and
  `an_emptied_atlas_page_is_released_individually_while_another_page_keeps_live_entries`); image
  uploads past the hard limit are refused cleanly
  (`texture_cache_refuses_upload_past_hard_limit_without_corrupting_cache`); float images at their
  own size: `a_float_image_is_charged_at_eight_bytes_a_pixel`.
- What a device takes ahead: `a_device_holds_little_memory_before_a_frame_asks` (both requests, by wgpu's own report) and
  `a_frame_admits_what_its_draws_bind`. The times and the memory of a process are of a run by hand.
- The report: `a_skipped_frame_leaves_the_painters_work_to_the_next_report` (a skipped frame
  carries the ledger's snapshot) and `flui-devtools`'s produced-frame tests (each holder's bytes
  and the overrun reach the capture and the trace).
- The glyph atlas: its pages, which [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)
  made cache whole (`the_pages_are_reported_as_cache_and_a_dropped_texture_as_retiring`), and its own
  frame counter, closed by each frame's pass
  (`a_window_frame_that_presents_twice_closes_an_atlas_frame_per_pass`).
- `rg` finds none of `DEFAULT_IDLE_BUDGET_BYTES`, `DEFAULT_BUDGET_BYTES`, `MAX_MESH_CACHE_BYTES`,
  `end_frame_maintenance`, `settle_recording_cache`, `reclaim_transient_pools`, `ReclaimMode` or
  `recording_cache_bytes` in `crates/`.
- Warm-frame creations and hardware counter parity: `GpuWork` counts `texture_creations` and
  `bind_group_creations`, `warm_frame_creates_no_textures_or_bind_groups` pins zero creations
  across warm frames with twenty gradient and clip segments and an updated external texture, and
  `ledger_gpu_bytes_match_wgpu_internal_counters_within_five_percent` checks the ledger's GPU
  total against `wgpu`'s `counters` feature within 5%.

## Pros and cons of the options

### 1. Constants plus the retained target

- Good, because it is a few lines.
- Bad, because the total stays the sum of constants nobody chose together, and eviction keeps
  five orders on five clocks.

### 2. Polled holders, one pass

- Good, because holders keep their structure.
- Bad, because a holder that computes its bytes on demand walks its entries at each read, a
  ceiling checked at the end of a frame does not bound the frame's peak, and nothing orders one
  holder's entries against another's.

### 3. Charge at insert, one clock

- Good, because the count is made where the bytes are, once, and Skia's caches charge the same
  way (`fBudgetedBytes` added on insert and subtracted on purge, `graphite/ResourceCache.cpp`).
- Bad, because every holder answers `MemoryHolder`, and an atlas can free only whole pages.

### 4. Window-sized caches

- Good, because the bound scales with the screen.
- Bad, because it bounds each cache and leaves targets, pools and attachments unbounded; Flutter's
  raster cache has no byte limit (`flow/raster_cache.h:72-92,141`).

### 5. Separate CPU and GPU budgets

- Good, because on a discrete GPU a shortage of video memory evicts only what frees it.
- Bad, because on unified memory the two budgets bound one pool twice, no host's notice names a
  space, and the order needs a rule to rank an entry against two totals.

### 6. A wall clock

- Good, because an age means the same time at every refresh rate.
- Bad, because a stalled or hidden application loses its caches to time while it asks for no
  room, and tests need a clock where ticks need none.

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
