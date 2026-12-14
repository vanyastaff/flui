# ADR-0091: One owner thread hosts isolated UI runtimes; one raster thread per GpuContext

- **Status:** Accepted (2026-10-30)
- **Superseded-by:** [ADR-0266](ADR-0266-one-owner-thread-ui-runtimes-isolate.md) for §1 (one owner
  thread is the model, not a stage before per-runtime threads; the spike and `OwnerExecutor` are
  withdrawn)
- **Superseded-by:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  for §6 only (the optional move of the raster owner into the runtime once ADR-0087 §1 lands: ADR-0087
  §1 is withdrawn, and the raster executor stays in `flui-engine`)
- **Amended by:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  for §3, §4 and §7, which it gives their shape: one raster executor owns the `GpuContext`, inline or on the raster
  thread per §5's table; each presentation is a slot of the context, holding what §4 calls its
  raster owner state and §7's external textures; the owner thread keeps a `SurfaceFactory` over
  the context's instance, whose display is the platform's connection rather than the first
  window's; `wgpu::PipelineCache` is used only where the adapter supports it (Vulkan).
- **Date:** 2026-09-25
- **Amends:** [ADR-0027](ADR-0027-owner-affine-ui-realms.md) (the verdict and §1: UI runtimes are
  isolated, not concurrent, through H2; §5: one raster thread serves several presentations' raster
  owners), [ADR-0045](ADR-0045-raster-lane.md) (decision 2: one `GpuContext` per application
  instead of GPU services per owner thread, atlases single-owned on the raster thread; the
  acceptance criterion becomes per platform)
- **Related:** [ADR-0037](ADR-0037-presentation-ownership-domains.md),
  [ADR-0044](ADR-0044-driver-loop-hybrid.md), [ADR-0047](ADR-0047-unified-execution-services.md),
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md),
  [ADR-0063](ADR-0063-the-renderer-owns-its-surface-target.md),
  [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md),
  [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md),
  [ADR-0086](ADR-0086-signal-writes-through-event-context.md),
  [ADR-0087](ADR-0087-raster-contract-and-cpu-backend.md),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md)
- **Refs:** decisions D9 and D13 in the [decision index](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/design/decisions.md); target shape
  in [architecture](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/design/architecture.md)

## Context

[ADR-0027](ADR-0027-owner-affine-ui-realms.md)'s verdict says "Multiple UI runtimes may execute
concurrently", and its §1 lets "Win32, Linux and headless … use distinct owner threads". The code
has one owner thread. A single `thread_local!` `APP_RUNTIME` hosts every UI runtime on desktop,
Android and wasm (`crates/flui-app/src/app/runner/host.rs:24-47`), and its own doc says why it
stays there: "The platform callback surface still requires `Send`, so the `!Send` UI runtime this holds
remains in owner TLS". Those callbacks are `Box<dyn Fn() -> bool + Send>` and similar
(`crates/flui-native/src/traits/platform.rs:319`). ADR-0027's Open questions call this
transitional, but the verdict states concurrency as fact.

What rules out parallel layout inside a UI runtime is the pipeline's storage, not the render-object
types: `PipelineCell(Rc<RefCell<PipelineOwner>>)` (`crates/flui-rendering/src/pipeline/owner/cell.rs:51`).
When this record was written the render-object bounds pointed the other way —
`RenderView::RenderObject` had to be `Send + Sync`, although ADR-0027 §9 says render objects are
not `Send + Sync`. The flip of §1 removed that bound (`crates/flui-view/src/view/render.rs`).

On the raster side, [ADR-0045](ADR-0045-raster-lane.md) was still Proposed when this was written,
and production ran inline:

- Every native window (desktop, Android, iOS) was a slot on the loop's one inline raster executor
  (`crates/flui-app/src/app/runner/raster_host.rs`, ADR-0305), turned on the owner thread with no
  lock.
- No production raster thread existed; the Wayland host draws on one now (§5).
- The web's canvas is a slot on the same inline executor, attached once the page's GPU context
  has been awaited (`crates/flui-app/src/app/runner/web.rs`).
- Every renderer creates its own `wgpu::Instance`, surface and adapter,
  and every painter builds its own glyph atlas
  over the process-wide font system (`crates/flui-engine/src/painter.rs`).

ADR-0045 decision 2 scoped GPU services to one owner thread, shared only the `ShaderCache`, kept
the glyph atlas per surface, and rejected process-wide sharing because it "reintroduces a
process-global GPU resource". Its revisit condition was three or more surfaces with measured
duplicate atlas residency or pipeline compiles. The review found a second problem with per-window
threaded lanes: a glyph atlas shared across them needs a lock on the raster path, which AGENTS.md
forbids for per-frame state.

## Decision

### 1. Runtimes are isolated, not concurrent, through H2

One owner thread per process hosts every UI runtime from H0 through H2. Runtimes keep everything
ADR-0027 gives them — their own scheduler, GlobalKey scope, focus, channels and shutdown — and
never share mutable state, but they take turns on that one thread. ADR-0027's verdict now reads:
"Each `UiRuntime` has exactly one owner executor and performs its UI transaction serially. Runtimes
are isolated from each other; through H2 they share one owner thread." §1's per-platform
UI runtime-to-thread sentence is replaced by this section.

Per-UI runtime owner threads on Win32 and Linux are an H2 spike behind an `OwnerExecutor` trait. Its
success metric: with one window's UI runtime blocked, another window stays within its frame budget.
Adopting them needs its own ADR, and needs the platform callbacks to stop requiring `Send`
([ADR-0082](ADR-0082-platform-api-contract-crate.md)) and the UI traits to become `!Send` as
ADR-0027 §9 already requires. That flip — `Listenable: Send + Sync` and `ListenerCallback`
(`crates/flui-foundation/src/notifier/mod.rs:78`, `:46`), `RenderView::RenderObject`, and
`RenderObject::metadata()`'s `Arc<dyn Any + Send + Sync>`
(`crates/flui-rendering/src/traits/render_object.rs:661`) — is conformance work ADR-0027 already
demands, and this ADR schedules it: it lands **before the first crates.io publication** of any
FLUI crate, together with the callback signature change of
[ADR-0086](ADR-0086-signal-writes-through-event-context.md), because both change public bounds
and signatures, and a break after the first publication reaches every downstream crate. The
owner set this deadline on 2026-09-25; it replaces the earlier "no later than the H3 freeze".
It is earlier than per-UI runtime owner threads could be adopted, so that older condition holds
automatically. Each callback family that loses `Send` gets its event context in the same change,
as ADR-0086 requires. No runtime behaviour before H2 depends on the flip; the publication does.

### 2. No parallel layout inside a UI runtime

Parallel layout within one UI runtime is not a goal, and the barrier is named: `PipelineCell` is
`Rc<RefCell<…>>`. ADR-0027 §10's four preconditions for revisiting it stand unchanged.

### 3. One `GpuContext` per application

`GpuContext` holds the instance, adapter, device, queue, `wgpu::PipelineCache`, the closed effect
catalogue with its pre-warm, and the atlases. There is one per application. It is owned by the
runtime host and handed once to the raster executor, which owns it; the context holds every slot and lends each the device as it draws; it is never a
`static` and never reached ambiently ([ADR-0097](ADR-0097-no-process-global-state-gate.md) gates
that). This is what distinguishes it from the process-global resource ADR-0045 rejected: sharing
is a constructor decision, as ADR-0027 §1 already describes `SharedEngineServices`.

Surfaces are created from the context's instance, because an adapter resolves a compatible
surface against the instance that created it ([ADR-0045](ADR-0045-raster-lane.md) decision 2).
Adapter selection stays as ADR-0045 describes: the first window picks, for the process.

Device loss is a `GpuContext` event: every presentation's frames are rejected until the context
is rebuilt, so one device loss blanks every window for at least a frame (ADR-0045 already accepted
this per owner thread; there is now one owner thread).

### 4. One raster thread per `GpuContext`, atlases single-owned

One raster thread serves every presentation of a `GpuContext` through H2. The glyph atlas and the
image atlas live on that thread with exactly one owner and no lock. Each presentation keeps its
own slot state — its inbox, its `SurfaceGeneration` counter (ADR-0045 decision 4), its
surface — so ADR-0027 §5's "bound to one presentation" still holds per slot; what changes
is that several slots share one executor. Per-window raster threads with per-window atlas
preparation and a merged upload are the alternative the H2 spike measures, with an atlas
contention counter as its metric.

### 5. Acceptance is per platform

ADR-0045's single criterion becomes a table. A platform is threaded when surface acquisition and
present run on the raster thread and the ADR-0045 pacing budget (median, p90 and max
inter-present interval against the display period) holds on that platform. The Wayland host is threaded (ADR-0305 §10, its run recorded in `docs/platform-parity.md`); every other native window, X11 included until a run on a real X server, draws through the inline executor, so the Lane column is the target a threaded placement there has to meet.

| Platform | Lane | Reason recorded |
|---|---|---|
| Win32 | threaded | — |
| Linux (Wayland) | threaded | — |
| Linux (X11) | threaded once run | Xvfb has no vsync, so its run could not judge pacing; an unmapped window's `Fifo` present may block the one raster thread (`docs/gaps.md`) |
| macOS | inline | `wgpu-hal`'s Metal `acquire_texture` messages `NSWindow` from the acquiring thread; ADR-0045 decision 1 and its reopen condition (tracked as issue #653) |
| wasm | inline | no raster thread; the canvas is a slot of the inline executor |
| Android, iOS | inline until measured | no platform reason is recorded against threading; the lane is threaded once a device run meets the budget |

### 6. The raster owner stays in `flui-engine`

The raster owner moves into the runtime only after [ADR-0087](ADR-0087-raster-contract-and-cpu-backend.md)
has moved `RasterBackend`, `PresentOutcome` and a wgpu-free `RasterError` into `flui-layer`,
so the runtime can hold it without reaching wgpu. The move is optional and not part of H0.

### 7. External content

External GPU content registers its textures on the `GpuContext` and is composited on the raster
thread. Because there is one queue, ordering between the producer's submission and the frame that
samples it is queue order; the fence contract for producers on other threads is written with the
first consumer (the external-content spike), not here.

## Alternatives considered

- **Per-UI runtime owner threads now.** Rejected for H0–H2: the platform callbacks still require
  `Send`, so the `!Send` UI runtime cannot leave the one TLS cell, and there is no measurement that a
  second owner thread helps a real workload. It remains the H2 spike.
- **Per-window raster threads with a shared atlas.** Rejected: the shared atlas needs a lock
  touched every frame. Per-window atlases avoid the lock but duplicate residency; the spike
  weighs that against isolation.
- **Accept ADR-0045 by a status change.** Rejected: its criterion is a single CI budget on the
  one platform CI runs, which would call macOS, web and mobile done by default.
- **GPU services per owner thread (ADR-0045 as written).** Superseded by this ADR's premise: with
  one owner thread, "per owner thread" and "per application" coincide, and naming it per
  application makes the ownership explicit instead of incidental to the thread count.

## Consequences

- ADR-0027's concurrency claim becomes true to the code; multi-window isolation is unchanged.
- One device and one atlas set serve every window: less memory and fewer pipeline compiles than
  per-window stacks, and one device loss affects every window.
- One raster thread presents several surfaces in turn. A present that blocks on one surface
  (`Fifo`, an occluded window) can delay another window's present; how much is unmeasured and is
  what the H2 spike and the per-platform budget measure.
- No window's raster path holds a lock: the owner talks to the executor through its commands, and
  the inline platforms turn it on the owner thread (ADR-0305 §12).
- Glyph rasterization moves to the raster thread, which needs a rasterizer that does not take the
  shaping lock; [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §5 provides it.
- [ADR-0067](ADR-0067-engine-owned-glyph-atlas.md)'s atlas moves from each painter to the
  `GpuContext`.

## Verification

- One device and one glyph atlas serve every window:
  `every_slot_shares_one_device_one_glyph_atlas_and_one_pipeline_per_format`
  (`crates/flui-engine/src/gpu_context/tests.rs`) drives slots of two sizes and two formats
  through the raster executor and counts one `wgpu::Instance` and one frame painter, which owns
  the glyph atlas, with nothing built again on a second draw; CI's `test (gpu)` job runs it on a
  real adapter.
- No `static` holds a `GpuContext`, a device or an atlas: the reader rule "No process-global
  state" of AGENTS.md, since [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  retired ADR-0097's gate.
- One thread uses each atlas at a time: `GlyphAtlas` and `TextureAtlas` are pinned `Send` and not
  `Sync` (`static_assertions` in `crates/flui-engine/src/resources/glyph_atlas.rs` and
  `atlas.rs`). That neither holds a lock is read before a merge, not checked: a lock inside a
  `!Sync` type keeps it `!Sync`.
- Not built yet ([gaps](../gaps.md#accepted-adr-sections-not-built-yet)): §5's per-platform pacing
  budget in CI for Linux with a recorded run for Win32, and the "one window blocked, the other
  within budget" test with its atlas contention counter.
