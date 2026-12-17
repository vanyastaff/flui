# ADR-0431: Image loads wait for their slots by viewport level, and a KTX2 container decodes as an encoded image

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Supersedes:** [ADR-0250](ADR-0250-asset-registry-keeps-decoded-images.md) §3, only its order:
  "Load slots are granted in admission order", the decode slot's "earliest-admitted" and "Priority
  among live loads is admission order". The slot counts, the reservation at admission and the
  work-conserving decoder stand.
- **Superseded in part by:** [ADR-0474](ADR-0474-an-image-holds-pixels-or-ktx2-blocks-and-a-ktx2-image-decodes-only-for-an-upload-that-needs-it.md)
  (§3: what an image built from a container holds, and where its levels decode).
- **Related:** [ADR-0279](ADR-0279-image-loads-run-on-the-lanes-their-caller-holds.md) (the lanes a
  load runs on), [ADR-0387](ADR-0387-each-ui-runtime-keeps-one-image-cache.md) (one cache per UI
  runtime), [ADR-0422](ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md) (the size a
  load keeps)
- **Sources:** `chromium/src` `cc/tiles/tile_priority.h` (`TilePriority`: `NOW`, `SOON`,
  `EVENTUALLY` bins, re-binned every frame) and `cc/tiles/tile_manager.cc` (image decodes queued
  at their tile's priority); `flutter/flutter` 3.50.1
  `packages/flutter/lib/src/widgets/scroll_aware_image_provider.dart`
  (`Scrollable.recommendDeferredLoading` defers a load while a fling is fast; `ImageCache` keeps
  no priority); `bevyengine/bevy` 0.17 `crates/bevy_asset/src/server/mod.rs` (`AssetServer::load`
  spawns on the `IoTaskPool` in request order); `facebook/fresco` `imagepipeline`
  `PriorityStarvingThrottlingProducer` and `Priority` (`HIGH` for a visible request, raised and
  lowered while queued); `KhronosGroup/KTX-Software` 4.4 `lib/basis_transcode.cpp` and
  `BinomialLLC/basis_universal` (UASTC and ETC1S transcoded to the GPU's own format at load);
  `UniversalGameExtraction/texture2ddecoder` 0.1.2 (BC1 to BC7, ETC1/ETC2/EAC, ASTC of every block
  size, `no_std`, no `unsafe`)

## Context and problem statement

`ImageCache` bounds what it puts on the lanes: four load slots per decode thread and one decode
slot per decode thread, handed out by `OrderedSlots` in admission order (ADR-0250 §3). During a
fling over a long list, rows are mounted in the cache extent ahead of the viewport, shown, moved
behind it and disposed. Their loads are admitted in that order, so a row the user stops on waits
behind the rows laid out before it, prefetch ones included. ADR-0250 relied on disposal to cancel
the rows that left, which leaves the cache extent's rows ahead of the visible ones.

Separately, `flui-painting` parses `KTX 2.0` containers and `flui-engine` uploads their blocks,
but no load reached them: `Image::decode` read PNG, JPEG and GIF only, so `Image::asset` of a
`.ktx2` failed. `TextureCache` mapped `BC1` RGB to no device format and always decoded it on the
CPU, and `BC7`, `ETC2` and `ASTC` showed nothing on an adapter without their compression feature.

## Decision drivers

- An image shown in the viewport decodes before an image laid out for prefetch, however late it
  was admitted.
- One caller's demotion must not demote a load another caller shows: loads are shared per source.
- A cache whose callers name no priority keeps today's order, and nothing is preempted: a slot
  holder may be reading or decoding.
- The frame path stays synchronous, and the cache stays below `flui-view` (ADR-0279).
- With the software decoder on, every `Ktx2Format` shows on any adapter; off, the default release
  sizes in `perf/size.toml` and the facade's default crate graph do not move.

## Considered options

Order:

1. FIFO, with Flutter's deferral: start no load while a fling is fast.
2. Two levels, visible and prefetch, by admission within a level; the caller holds a shared
   priority it raises when its image is painted (chosen).
3. Continuous priority by distance to the viewport, re-binned every frame, as Chrome's tiles.
4. LIFO: the latest request first.

Software decode:

- A. `texture2ddecoder` behind an off-by-default feature (chosen).
- B. `bcdec_rs` for BC7, `astc-decode` for ASTC and an ETC2/EAC decoder of our own.
- C. Basis Universal transcoding (`libktx`, `basisu`).
- D. A compute shader that decodes the blocks on the GPU.

## Decision

Option 2 and option A.

### §1 Two levels

`OrderedSlots` keeps two maps keyed by `AdmissionOrder`, visible and prefetch, and serves the
earliest visible waiter, else the earliest prefetch waiter. A free slot still goes to any caller
while no one waits, and a slot already held is never taken back.

```rust
#[non_exhaustive]
pub enum LoadPriority { #[default] Visible, Prefetch }

#[derive(Clone)]
pub struct SharedPriority { /* level + weak votes, under a CrossThreadMutex */ }
impl SharedPriority {
    pub fn new(level: LoadPriority) -> Self;
    pub fn set(&self, level: LoadPriority); // moves every load still waiting under it
}
impl LoadServices { pub fn priority(self, priority: SharedPriority) -> Self; }
```

Each subscriber of a load casts one vote. A load's `Rank` counts its visible votes, and it waits at
the visible level while one or more remain, so a shared load follows the highest level any caller
asks for. A subscriber given no priority votes visible, which keeps a priority-blind cache in
admission order. A queue reads the rank under its own lock when a load joins and again in
`reprioritize`, which every change of a vote calls after it has released the priority's lock, so
the later read sees the later vote whatever the interleaving. The lock order is the cache's, then a
priority's; a priority's lock is never held while a queue's or the cache's is taken.

### §2 The `Image` widget raises its priority once painted

The `Image` state starts its `SharedPriority` at `Prefetch` and sets it to `Visible` in its
post-frame check once `DisplayDemand::painted` is true. `RenderImage::paint` records the paint and
wakes the state at the first one. A sliver paints only the children in its visible extent, so an
image laid out in the cache extent is unpainted. A state without a post-frame queue starts at
`Visible`, since no check would raise it. Leaving the cache extent disposes the row and cancels
its load (ADR-0279 §2); an image moved from the viewport into the cache extent is not demoted,
since a retained layer is not painted again ([gaps](../gaps.md)).

`ExecutionServices`' lanes stay FIFO: the cache spawns a load on the IO lane only once it holds a
load slot, so the order the slots are granted is the order the lanes see.

### §3 A KTX2 container is an encoded image

`Image::decode` and `Image::decode_at` recognise the `KTX 2.0` magic, check the header's
`width * height * 4` against `MAX_DECODED_IMAGE_BYTES` before reading a level, and return
`Image::from_ktx2`, which keeps the blocks and mip levels for the upload and no pixels; the texture
cache decodes them only for a device without the format (ADR-0474). A container keeps its
source size whatever the request asks: blocks do not reduce without being encoded again, and the
source covers every request (ADR-0422 §4).

`TextureCache` maps a `KTX2` format through `ktx2_native_format`. `BC1` RGB uploads as
`Bc1RgbaUnorm` unless a block selects index 3 in 3-colour mode, the one texel that decodes opaque
in RGB and transparent in RGBA; such an image decodes on the CPU.

### §4 `ktx2-software-decode`

The feature of `flui-painting`, forwarded by `flui-assets`, `flui-engine`, `flui-sdk` and the
facade, makes `Ktx2Image::decode_level_rgba8` decode `BC7`, `ETC2` RGBA8 and `ASTC 4x4` through
`texture2ddecoder`, and `Ktx2Format::supports_cpu_decode` answer `true` for them. Off by default.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Rows shown when a fling over 10 000 rows stops | decode before every prefetched row, which follow by admission | `visible_rows_decode_first_after_a_fling_over_ten_thousand_rows` |
| A shared load demoted by one subscriber | stays visible | `a_load_waits_at_the_highest_level_its_subscribers_ask_for` |
| `KTX2` BC7, ETC2, ASTC through the cache | parsed at source size, blocks kept | `ktx2_assets_decode_on_the_lanes_at_their_own_size` |
| `Ktx2Format`s shown with the feature on lavapipe, CPU path forced | 3 of 3 within one level | `ktx2_block_formats_show_where_the_adapter_or_the_cpu_decodes_them` |
| Default graph and sizes | `crates_linux` 270, `crates_wasm32` 170, no new crate in the default build | `perf/size.toml`, the `deps` and `size` jobs |

### Consequences

- Good, because the rows a fling stops on decode next, and a priority-blind caller sees no change.
- Good, because a `.ktx2` asset loads through `Image::asset` with its blocks uploaded natively
  where the adapter has the format, and `BC1` RGB uploads natively when it decodes alike.
- Bad, because up to `LOADS_PER_DECODE_THREAD` prefetch loads already holding load slots finish
  before a visible load admitted after them: nothing is preempted, as in Chrome.
- Neutral, because the software decoder brings `paste`, a build-time proc-macro marked
  unmaintained (`deny.toml`, RUSTSEC-2024-0436), into feature builds only.

### Confirmation

The tests in Targets, plus `ktx2_formats_upload_natively_only_where_the_device_decodes_them_alike`
and `ktx2_bc1_rgb_in_four_colour_mode_reads_back_opaque` (`flui-engine`),
`a_ktx2_container_decodes_at_its_own_size_with_its_blocks_kept`,
`a_ktx2_header_past_the_decoded_limit_is_refused_before_its_levels_are_read` and
`block_formats_decode_on_the_cpu_as_the_feature_says` (`flui-painting`, with and without the
feature), and the render-object harness row
`image_marks_its_display_demand_painted_at_its_first_paint`.

## Pros and cons of the options

### 1. FIFO with deferral

- Good, because it needs no new type: a fast fling starts nothing.
- Bad, because the deferral ends when the fling slows, and the loads then start in admission order:
  the cache extent behind still precedes the rows shown.
- Bad, because it judges velocity, a proxy for visibility that the viewport knows outright.

### 2. Two levels and a shared priority (chosen)

- Good, because a level change moves a waiting load in O(log n) and a release is O(log n).
- Good, because the vote count makes a shared load's level the highest any caller asks for.
- Bad, because a caller must hold and set the priority: only the `Image` widget does.

### 3. Distance bins re-binned every frame

- Good, because it orders the prefetch rows too, nearest first.
- Bad, because every pending load is re-ranked each frame, work proportional to the queue, and the
  cache below `flui-view` would need the viewport's geometry.

### 4. LIFO

- Good, because the latest request is usually the one in view, at no cost.
- Bad, because prefetch rows ahead are the latest requests during a fling, and a demoted row
  keeps its place: the order is a guess the viewport can replace with a fact.

### A. `texture2ddecoder`

- Good, because one pure Rust crate with no `unsafe` decodes all three families at every block
  size.
- Bad, because it depends on `paste`, and it is off by default, so the default build cannot show
  `BC7`, `ETC2` or `ASTC` on an adapter without them.

### B. Three decoders

- Good, because no unmaintained dependency.
- Bad, because an ETC2/EAC decoder of our own is code with five block modes to review and fuzz.

### C. Basis Universal

- Good, because one supercompressed file transcodes to the format each adapter has.
- Bad, because `libktx` and `basisu` are C++ (a C++ build and `unsafe` bindings), and they read
  BasisLZ and UASTC, which `Ktx2Image::parse` refuses today.

### D. A GPU decoder

- Good, because no CPU decode at load.
- Bad, because WebGL2 and some GLES adapters lack the compute shaders it needs, which are the
  adapters without block compression.

## More information

Left out: the ICC and CICP profiles of PNG and JPEG, a demotion when an image leaves the viewport
for the cache extent, and a widget scenario of the order an application sees ([gaps](../gaps.md)).
