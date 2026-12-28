# ADR-0444: An external surface is lent for one access that ends when the GPU has run the frames that sampled it

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Revised:** 2026-12-28 (§7: who builds a surface over a DMA-BUF or a hardware buffer promises its layout in `unsafe`)
- **Supersedes:** [ADR-0233](ADR-0233-external-texture-registry.md) for its sentence on the kind
  of a frame only (a frame is a CPU image, and a GPU texture is not imported): a frame is a CPU
  image or a lent GPU surface. The registry, its ids, its updates and the slot's uploads stand.
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §8 (how a texture frame reaches the raster side),
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) (the slot
  that keeps a window's textures),
  [ADR-0100](ADR-0100-prepared-gpu-work-and-retained-frame-commit.md) (a submission holds what it
  reads until the queue reports it done),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §2 and §3 (what crosses a thread),
  [ADR-0082](ADR-0082-platform-api-contract-crate.md) (where OS bindings live),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md) (the
  deferred pipeline list),
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (user code runs after
  state is committed)
- **Sources:** wgpu and wgpu-hal 31.0.1 as `Cargo.lock` pins them, read in the registry:
  `wgpu-hal/src/vulkan/device.rs` (`texture_from_dmabuf_fd`, `texture_from_raw`,
  `enabled_device_extensions`), `wgpu-hal/src/vulkan/adapter.rs` (the optional DMA-BUF
  extensions a device enables), `wgpu/src/api/device.rs` (`create_texture_from_hal`,
  `create_external_texture`), `wgpu-types/src/features.rs` (`EXTERNAL_TEXTURE`,
  `TEXTURE_FORMAT_NV12`). Other projects are cited by the name of the type or document, not at a
  pinned commit.

## Context and problem statement

An external texture is fed with CPU frames: `TextureRegistration::submit_frame(Image)` hands over
straight-alpha RGBA8, and the slot uploads it with `Queue::write_texture` before the frame that
draws it (ADR-0233). A hardware video decoder, a camera and another renderer produce their frames
on the GPU. To show one, an application reads it back, converts it to RGBA on the CPU and FLUI
uploads it again:

| Fact | Evidence |
|---|---|
| A 3840×2160 RGBA8 frame is 33.2 MB, so 60 frames a second upload 1.99 GB/s, after a readback of the same size | `ExternalTextureRegistry::upload`, `crates/flui-engine/src/resources/external_textures.rs` |
| The same frame as the decoder holds it, NV12, is 12.4 MB in two planes | 3840·2160·1.5 bytes |
| The engine already keeps an imported allocation alive until the queue reports the submissions that sampled it done | `CompletionHold`, `crates/flui-engine/src/device/domain.rs` |
| wgpu wraps a backend texture as its own without a copy, and its Vulkan backend imports a single-plane DMA-BUF | `Device::create_texture_from_hal`, `hal::vulkan::Device::texture_from_dmabuf_fd` |
| wgpu's `ExternalTexture`, the form of WebGPU's `GPUExternalTexture`, is offered on DX12 and Metal only and its feature is documented as in progress | `wgpu-types/src/features.rs`, `EXTERNAL_TEXTURE` |

Scope: the contract between a producer of GPU surfaces and the raster side (`flui-layer`,
`flui-engine`), the Y'CbCr conversion, and the imports per platform. How does a producer lend a
GPU surface to a frame so that no texel is copied, the producer knows when the buffer is its own
again, and a device that cannot take the surface costs the frame nothing?

Targets, each held by a test of the Confirmation section:

| Target | Bar |
|---|---|
| Texel bytes copied between CPU and GPU per frame of a surface stream | 0, at any size |
| Queue writes the engine makes for a surface or its conversion | 0 per frame |
| Y'CbCr to R'G'B' for BT.601, BT.709 and BT.2020, limited and full range | within 2 codes of 255 |
| The producer is told its buffer is free | once, after the GPU has run every frame that sampled it, on every exit |
| A surface the device cannot import | a typed refusal, the texture's previous image stays, the frame draws |

## Decision drivers

- The bar is no copy: a path that uploads, or that converts on the CPU, misses it by 12 to 33 MB
  a frame.
- The frame path is synchronous (`AGENTS.md`): a frame cannot wait for a producer's fence, and a
  wait reported where nothing serves it spins a loop.
- Accepted work is delivered or refused on every exit: a producer that never learns its buffer is
  free leaks its decoder's pool after a handful of frames.
- A recorded draw outlives the registry entry it read: the scene is retained, a recording is
  kept, and a submission runs on the GPU after the CPU side of its frame is finished.
- wgpu is the only GPU edge of the workspace. What it does not expose (a wait semaphore on a
  submission, a Y'CbCr sampler, an exported fence) is not available to this design without a
  second graphics API beside it.
- One pipeline on every backend: a conversion that exists on two backends of four is two code
  paths to keep in step.
- OS bindings stay in `flui-native` (ADR-0082), and a value crosses a thread because the compiler
  proves it may (ADR-0323 §3).
- A pull request runs on Linux with a software Vulkan: what cannot run there is typed, refused
  and recorded as owed, not claimed.

## Considered options

1. Keep the copy: a producer reads its surface back and submits CPU frames.
2. Give the content an OS compositor layer of its own (an overlay plane) under or over the window's
   surface.
3. wgpu's `ExternalTexture` (`GPUExternalTexture`): bind the planes as one `texture_external` and
   let the shader translator convert.
4. Dawn's `SharedTextureMemory`: `BeginAccess` with the producer's fences, `EndAccess` returning
   the consumer's fences.
5. A lent surface with one access whose end is the completion of the frames that sampled it, its
   planes imported as ordinary textures and converted by one pipeline of the engine.

## Decision

Chosen option: 5, because it is the only one that meets the bar on every backend with what the
pinned wgpu exposes. It takes option 4's model, an access with a begin and an end, and replaces
the fence `EndAccess` returns by the fact the engine already tracks: the queue has run the
submissions. Option 2 saves more power and stays owed
([gaps](../gaps.md#video-and-external-content-never-reach-an-os-compositor-layer)).

### §1. A producer lends a surface through its texture's registration

`flui-layer` holds the contract, beside the registry it extends:

```rust
impl TextureRegistration {
    pub fn submit_frame(&self, frame: Image);
    pub fn submit_surface(&self, surface: ExternalSurface);
}

pub struct ExternalSurface { /* size, format, memory, end callback */ }
impl ExternalSurface {
    pub fn new(size: (u32, u32), format: SurfaceFormat, memory: SurfaceMemory) -> Self;
    pub const fn with_buffer_key(self, key: SurfaceBufferKey) -> Self;
    pub fn ended(self, ended: impl FnOnce(SurfaceEnd) + Send + 'static) -> Self;
}

pub struct SurfaceBufferKey { pub buffer_id: u64, pub generation: u64 }
#[non_exhaustive]
pub enum SurfaceFormat { Rgba8(SurfaceAlpha), Bgra8(SurfaceAlpha), Nv12(YuvColor), P010(YuvColor) }
#[non_exhaustive]
pub enum SurfaceMemory {
    #[cfg(target_os = "linux")] DmaBuf(DmaBuf),
    #[cfg(windows)] DxgiSharedHandle(DxgiSharedHandle),
    #[cfg(any(target_os = "macos", target_os = "ios"))] IoSurface(IoSurface),
    #[cfg(target_os = "android")] AndroidHardwareBuffer(AndroidHardwareBuffer),
}
#[non_exhaustive]
pub enum SurfaceEnd { Sampled, Unused, Refused(SurfaceRefusal) }
#[non_exhaustive]
pub enum SurfaceRefusal { Unsupported, Size, Layout, Driver }
```

- A texture has one pending frame, an image or a surface: the newer replaces the older of either
  kind, as a frame replaces a frame, and `TextureUpdates` carries the two kinds in `frames` and
  `surfaces` with at most one entry for a texture between them.
- `SurfaceMemory` has a variant on the targets whose backend can import it. A target with none
  has no surface to build, which the compiler states, and its producers submit frames. Under
  the crate's `testing` feature it also has `Unbacked`, memory no device imports, for a test
  that installs planes of its own.
- A variant holds its platform's memory in a type of `std` (`OwnedFd`, on Windows `OwnedHandle`)
  or in an integer newtype, so `flui-layer` gains no OS binding and the surface is `Send` by its
  fields. It crosses to the raster side as a `worker-result`, and its callback as a `job`
  (ADR-0323 §2).
- The format carries what its samples mean: an RGB format its alpha, `Nv12` and `P010` their
  matrix and range.
  A conversion cannot be stated for a format that has none.

### §2. One access, ended by the last reader

The registry wraps a submitted surface in a `SurfaceAccess`, a shared handle. A clone is held by
each thing that still reads the buffer: the pending slot of the registry, the waiting or drawn
entry of a window's slot, the allocation imported from it, and through that allocation every
recorded draw, kept binding and submitted frame (`CompletionHold`, ADR-0100). The access ends
when the last clone drops, and the end runs the producer's callback once with a `SurfaceEnd`:

| `SurfaceEnd` | When |
|---|---|
| `Sampled` | a device imported the surface, and the queue has reported every submission that sampled it done |
| `Unused` | no device took it: a newer frame replaced it while it waited, its texture was retired, or its window was released |
| `Refused(reason)` | a device could not import it and none did |

- The allocation declares its access after its textures, so the planes are released before the
  producer is told.
- The callback is user code on whichever thread drops the last clone (a frame's end, the thread
  that polls the device, a producer's own `submit_surface`). It runs outside the registry's lock,
  and its panic is contained and logged where it runs (`flui_foundation::panic::catch`): no frame
  and no wgpu callback can carry it.
- From the submit to the callback the buffer is the raster side's to read. The producer does not
  write it, and holds whatever keeps its decoder from recycling it (a VA surface reference, an
  `IOSurface` use count) inside the callback's captures.

### §3. The producer finishes its writes; the frame waits for nothing

A surface is submitted when its content is complete: the producer waits for its own fence
(`vaSyncSurface`, a `poll` on the DMA-BUF's sync file, a D3D fence event) on its own thread before
it calls `submit_surface`. The raster side waits for no fence when it begins the access, and
exports none when it ends it, because the end is the completion of the GPU work.

This is weaker than option 4 in one respect, named as debt: the buffer returns one polled
completion later than a fence would allow, so a decoder's pool needs the frames in flight plus
two buffers, and a producer whose fence can only be waited on the GPU pays a CPU wait on its own
thread. The pinned wgpu has no place to attach a wait semaphore to a submission on Vulkan. Where a
backend has one (`ID3D12CommandQueue::Wait` through the hal queue), a consumer-side wait is an
addition to `ExternalSurface` and changes no other section.

### §4. Every surface is one or two ordinary textures, converted by one pipeline

An import yields `SurfacePlanes { first, chroma }`, `wgpu::Texture`s the registry validates like
any trusted import: `Rgba8Unorm` or `Bgra8Unorm` alone, for `Nv12` an `R8Unorm` luma plane and
an `Rg8Unorm` chroma plane of half its size in each direction, rounded up, and for `P010` the same
planes as `R16Unorm` and `Rg16Unorm`, refused `Unsupported` on a device without
`TEXTURE_FORMAT_16BIT_NORM`. NV12 and P010 are imported plane
by plane, which every backend can do with what wgpu exposes:

| Backend | The two planes |
|---|---|
| Vulkan, DMA-BUF | two single-plane images over the buffer's memory, `R8` and `GR88` at the planes' offsets and strides, the layout VA-API exports with `VA_EXPORT_SURFACE_SEPARATE_LAYERS` |
| Metal, IOSurface | `newTextureWithDescriptor:iosurface:plane:` for planes 0 and 1 |
| DX12, shared handle | one `NV12` resource, viewed through `TextureAspect::Plane0` and `Plane1` (`TEXTURE_FORMAT_NV12`) |

A draw of a two-plane allocation uses `pipelines::external_yuv`: the instanced texture pipeline's
vertex stage, instance and clip fold (`texture_instanced.wgsl`) with a fragment that samples both
planes at the draw's coordinates and applies the three rows of `YuvColor::rgb_rows` from a 48-byte
uniform buffer. The buffer of each matrix and range is created filled and kept for the replay's
life, so a frame writes nothing for it. The pipeline is an entry of the deferred list (ADR-0456 §6).

The rows undo the range scaling and the luma weighting of BT.601, BT.709 and BT.2020. The result
is nonlinear R'G'B' in the source's primaries, which the frame treats as encoded sRGB like every
other source ([gaps](../gaps.md#no-hdr-wide-gamut-or-colour-management)): BT.2020 primaries are
not mapped,
and BT.709's transfer is taken as sRGB's. Chroma is sampled at the luma coordinate, which is
centre siting; a source sited at the left, as H.264 and HEVC default to, is a quarter of a chroma
texel off horizontally.

### §5. A device that cannot take a surface refuses it, and the frame draws

The slot imports a waiting surface when it is about to draw, where it uploads a waiting image
(`KeptTextures::prepare`). An import that fails is a `SurfaceRefusal` recorded on the access for
that device; the texture keeps the allocation it had, the frame draws it, and the refusal is logged
once per `(TextureId, SurfaceRefusal)` on that device (reset when the device is replaced), not on
every frame. The producer reads the refusal in its callback and submits frames to that texture from
then on.

When a surface carries a `SurfaceBufferKey` `(buffer_id, generation)`, `ExternalTextureRegistry`
caches the imported `wgpu::Texture` and views per `(TextureId, SurfaceBufferKey)` on the current
device without holding the frame's `SurfaceAccess`, so repeated cycles through a fixed decoder
buffer pool reuse the GPU import with zero re-import calls while still ending each frame's access
when its submission completes. The cache is bounded (`MAX_CACHED_IMPORTS`), ages out unused entries
through `MemoryLedger` (`MemoryHolder`), and evicts on texture retirement, slot detach or device
rebuild.

There is no query before the first surface. The registry belongs to a presentation and knows no
device, a presentation can be drawn by two contexts, and a device is replaced after a loss: the
answer of a query would be stale by the time it is used, where a refusal is exact.

### §6. A new device imports the drawn surface again

A slot keeps the access of the surface each texture shows, as it keeps the image of a CPU frame,
and imports it again on a device that replaces a lost one. An import that consumes its handle is
given a duplicate (`OwnedFd::try_clone`), so the surface keeps its own. `SurfaceAccess` tracks
`Sampled` and `Refused` outcomes per device (`mark_sampled_on`, `refuse_on`), so a surface the new
device refuses leaves the texture without an image and reports `SurfaceEnd::Refused` to the
producer rather than masking the refusal behind the lost device's earlier `Sampled`.

### §7. The imports

Each import is one function of `crates/flui-engine/src/resources/external_textures/import.rs`,
`unsafe` under its own `#[expect(unsafe_code, reason = "…")]`, written against `wgpu::hal` and the
types it re-exports: the engine's manifest gains no OS binding, as its read of DXGI frame
statistics has none (`surface::present`).

- **Linux, Vulkan, built.** `SurfaceMemory::DmaBuf` holds a descriptor, an offset and a stride per
  plane and the DRM format modifier. The driver reads the buffer by them and need not check them, so
  `DmaBuf::new` is `unsafe`: the producer promises that they are the exporter's, as
  `AndroidHardwareBuffer::from_raw_addr` asks for a live buffer. wgpu-hal enables `VK_KHR_external_memory_fd`,
  `VK_EXT_external_memory_dma_buf` and `VK_EXT_image_drm_format_modifier` on a device wherever its
  adapter offers them, and wgpu names no feature for the import, so the slot reads the hal
  device's enabled extensions before it imports. Each plane goes through
  `hal::vulkan::Device::texture_from_dmabuf_fd` and `Device::create_texture_from_hal`, wrapped as
  cleared, since its texels are the producer's. A device without the three extensions refuses
  `Unsupported`; planes whose count or stride does not fit the format refuse `Layout` before the
  driver sees a descriptor; a driver error refuses `Driver`. wgpu's first barrier on the image
  starts from `VK_IMAGE_LAYOUT_UNDEFINED` without a foreign-queue acquire, which Mesa's drivers
  keep the contents across for an image without auxiliary surfaces; a compressed modifier may
  not, and a producer exports a linear or plainly tiled one until a run shows otherwise.
- **Windows, DX12, built and read back.** A `DxgiSharedHandle` holds the NT handle of
  `IDXGIResource1::CreateSharedHandle` (or `ID3D12Device::CreateSharedHandle`) as an `OwnedHandle`.
  The import is `ID3D12Device::OpenSharedHandle`, `hal::dx12::Device::texture_from_raw` and
  `create_texture_from_hal`, with NV12 and P010 as one multi-planar resource and two plane views
  (`Plane0`, `Plane1`). The handle is untrusted: the opened resource refuses `Layout` unless it is
  a 2D texture of the surface's size with one level, one layer and one sample, in the declared
  format's `DXGI_FORMAT` (`dxgi_formats`), in the driver's own layout and not denied to shader
  resources (`SharedResource::is_sampled_as`), since wgpu wraps and tracks it as exactly that.
  D3D12 has no keyed mutex: a producer on D3D11 shares an `ID3D11Fence` and waits for it, per §3.
- **macOS and iOS, Metal, built.** An `IoSurface` holds the send right of
  `IOSurfaceCreateMachPort` (`u32`), which the raster thread turns back into an `IOSurfaceRef`
  (`IOSurfaceLookupFromMachPort`), validates (`IoSurfaceShape::is_sampled_as` for extent, plane
  count, chroma dimensions and FourCC pixel format), wraps as one `MTLTexture` per plane through
  `MTLDevice::newTextureWithDescriptor:iosurface:plane:` and
  `hal::metal::Device::texture_from_raw`, and releases the `IOSurfaceRef` via `CFRelease`.
- **Android, Vulkan, built for RGBA and BGRA.** An `AndroidHardwareBuffer` holds the non-zero
  `AHardwareBuffer*` address, validates its `AHardwareBuffer_Desc` (`AndroidBufferShape::is_sampled_as`)
  and imports one image via `VK_ANDROID_external_memory_android_hardware_buffer` and
  `hal::vulkan::Device::texture_from_raw` (`TextureMemory::Dedicated`). A decoder's or a camera's
  opaque Y'CbCr buffer has a format only the driver knows, which Vulkan samples through a
  `VkSamplerYcbcrConversion` with an external format; wgpu exposes no such sampler, so NV12 and
  P010 refuse `Unsupported` on Android Vulkan and wait for wgpu or for option 2 (`SurfaceControl`).

A shape of this section that its platform's build or first run contradicts is changed by a record
that supersedes the bullet.

### Considered options in detail

**1. Keep the copy.**
- Good, because it runs on every device and needs no unsafe code.
- Bad, because it misses the bar by the whole frame, twice: a readback and an upload. Flutter's
  pixel-buffer textures (`FlPixelBufferTexture` on Linux, `PixelBufferTexture` on Windows) are
  this path, and its plugins moved off it to GPU surfaces (`FlTextureGL`,
  `kFlutterDesktopGpuSurfaceTypeDxgiSharedHandle`, Android's `SurfaceProducer`) for that cost.

**2. An OS compositor layer.**
- Good, because the display can scan the decoder's buffer out through an overlay plane without
  the GPU composing the frame, which no path through a shader matches for power.
- Bad, because a layer the OS composes is outside the retained scene: its clip, its order between
  FLUI's content above and below, an effect over it and its damage each need a decision no record
  has made, and it shares that seam with native views.

**3. wgpu's `ExternalTexture`.**
- Good, because the binding and the conversion are the standard's (`texture_external`,
  `textureSampleBaseClampToEdge`), with a transform and gamut matrices included.
- Bad, because the pinned wgpu offers it on DX12 and Metal and not on Vulkan, so Linux and Android
  would keep a second path, and its feature is documented as in progress.
- Bad, because it is a binding, not an import: its planes are `TextureView`s that still have to
  come from the hal, so it removes the fragment shader of §4 and none of §7.

**4. Dawn's `SharedTextureMemory`.**
- Good, because fences flow both ways on the GPU: the consumer's submission waits for the
  producer's fence, and the producer waits for the fence `EndAccess` returns, so neither side
  blocks a CPU thread and the buffer returns as early as it can. Chromium's `SharedImageBacking`
  rests on the same pair.
- Bad, because both halves need hooks the pinned wgpu does not have: a wait semaphore on a
  submission, and a fence exported from it, per backend.
- Neutral, because its model is this decision's: the access of §2 is its `BeginAccess` and
  `EndAccess`, and a fence in either direction is an addition to it.

**5. A lent surface with one access ended by completion.**
- Good, because it needs only `create_texture_from_hal` and `on_submitted_work_done`, which every
  native backend of wgpu has.
- Good, because the lifetime is a type: the allocation owns a clone of the access, so a frame that
  samples a returned buffer does not compile into existence.
- Bad, because of the latency and the CPU-side wait §3 names.
- Bad, because the conversion is the engine's to keep right (siting, transfer, primaries), where
  a Y'CbCr sampler or `texture_external` would carry it.

### Consequences

- Good, because a 4K60 NV12 stream whose producer tags its pool buffers with `SurfaceBufferKey`
  reuses cached GPU imports at sub-millisecond cost per frame with zero re-imports and zero texel
  copies, against 1.99 GB/s of upload after a readback.
- Good, because a producer has one rule for every exit: the callback runs once, and then the
  buffer is its own.
- Good, because the CPU path is untouched: `submit_frame` and its uploads are the fallback of a
  refusal and the only path on the Web.
- Bad, because Linux DMA-BUF, Apple `IOSurface` and Android `AHardwareBuffer` have not yet sampled
  a real producer buffer on physical hardware: lavapipe lacks `VK_EXT_image_drm_format_modifier`,
  and macOS, iOS and Android device runs are owed.
- Bad, because the engine holds platform `unsafe` import sites under `external_textures/import.rs`.
- Neutral, because the deferred pipeline list grows by one entry and one pipeline.

### Confirmation

- The compiler: an `ExternalSurface` is `Send` by its fields; `SurfaceMemory` has no variant on a
  target without an import; `ExternalAllocation` owns its `SurfaceAccess`.
- `flui-layer`: `each_matrix_and_range_decodes_its_own_codes` and
  `each_matrix_and_range_decodes_p010_codes`; the `external_surface` rows of `layer_it` (one
  pending frame across kinds, the end reported once on replacement, retirement and release,
  per-device refusal on device recovery, `SurfaceBufferKey`, the callback outside the lock, its
  panic contained).
- `flui-engine`: `a_stream_of_surfaces_writes_nothing_to_the_queue`;
  `nv12_planes_are_drawn_as_the_colours_their_codes_name` and
  `p010_planes_are_drawn_as_the_colours_their_codes_name`;
  `a_sampled_surface_ends_only_after_the_gpu_has_run_its_frame` and
  `a_failed_frame_lets_its_surface_go`;
  `a_waiting_surface_replaced_or_retired_ends_unused`;
  `a_surface_the_device_cannot_import_leaves_the_drawn_image`;
  `a_new_device_imports_the_drawn_surface_again`;
  `cached_imports_reuse_planes_across_buffer_pool_cycles`,
  `refusal_warning_logs_once_per_texture_and_device_and_resets_on_rebuild`,
  `cached_4k60_import_hits_stay_sub_millisecond`;
  `planes_that_do_not_fit_their_surface_are_refused`;
  `a_descriptor_that_is_no_dma_buf_is_refused_by_the_device`,
  `a_handle_that_is_no_dxgi_surface_is_refused_by_the_device`,
  `a_real_dxgi_shared_handle_is_sampled_and_cached_on_d3d12`,
  `a_mach_port_that_is_no_io_surface_is_refused_by_the_device`,
  `a_shared_resource_of_any_other_shape_is_refused`,
  `an_io_surface_of_any_other_shape_is_refused` and
  `an_android_buffer_of_any_other_shape_is_refused`.
- A run on the platform for each import, as its row of `crates/flui-native/platform-parity.toml`
  states: Windows DXGI RGBA8 readback and caching ran on an RTX 3070 Ti; Linux DMA-BUF, Windows
  DXGI NV12/P010 with D3D11/Media Foundation, Apple `IOSurface` and Android `AHardwareBuffer`
  hardware runs remain owed.
