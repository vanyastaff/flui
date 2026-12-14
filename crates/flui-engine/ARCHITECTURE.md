# flui-engine Architecture

`flui-engine` turns a [`flui_layer::Scene`] into wgpu draw calls. It is the
GPU end of FLUI's five-tree pipeline: everything above it (`Layer`, the
display list, the widget tree) is data; everything in here is the lowering of
that data onto one device, one queue, and — for a window — one surface.

wgpu is the engine, not a backend behind one. No other rasteriser (Vello,
Skia, a software path) is planned, and nothing here exists to make one
pluggable: the crate re-exports the exact `wgpu` it links against
(`flui_engine::wgpu`), its modules sit at the crate root, and the one trait
that abstracts over "a thing that renders a scene" ([`RasterBackend`]) is a
GPU-free test seam for the raster executor, not a plugin point.

The contract for the widget-facing behaviour is what a layer means and in what
order it paints; the reference for everything below the `Scene` is wgpu itself.
Cross-crate contracts carry an ADR; crate-local shapes are recorded under
[Mapping decisions](#mapping-decisions).

[`flui_layer::Scene`]: ../flui-layer/src/scene.rs
[`RasterBackend`]: src/executor/backend.rs

---

## Module map

Clip preparation keeps immutable bindings within one submission encoder. Its
key includes the clip snapshot, attachment mapping, dimensions and uniform
origin; a later encoder cannot borrow an earlier encoder's mask production.
Integral hard rectangular intersections use the exact root scissor only for
draw families that install it, including analytic shadows. Fractional edges,
antialiasing, nonrectangular clips and attachment rebases retain masks, except
where the pixels the draws can write all lie in the clip's interior (`MaskInterior`):
there the clip contains them and they draw without a mask
(`a_clip_that_contains_its_draws_resolves_no_mask`). The verdict is kept with the
clip's masks (`CropBinding::Contained`), so a later segment under the same clip
whose draws write only pixels of that crop takes it without lowering the clip again
(`held_binding`; `a_contained_clip_is_lowered_once_across_segment_barriers` admits
sixteen segments on a prepared-object budget that one lowering fits and sixteen do not).
`integral_hard_rect_clip_needs_no_mask_texture` and
`shared_clip_snapshot_survives_segment_barriers_with_one_mask_budget` pin pixel
coverage and resource admission through the painter. Unrepresentable clip
extents refuse without overflowing integer subtraction; the same case then
renders a healthy frame with the original budget.

Known circular-corner rounded rectangle and rounded superellipse path fills reuse
the direct SDF shape route for antialiased `SrcOver` fills without shaders. Radii must be
finite, nonnegative and no larger than half either extent. Degenerate and elliptical corners,
strokes and other paint semantics retain path tessellation. SSAA tile admission
intersects recorded tessellation scissors before allocating attachments, and
the downsample pass owns its transparent clear. Supersampled color and
independent coverage attachments clear in their first geometry pass, including
pool-bucket padding; destination-reading routes initialize before copying their
backdrop. `reused_ssaa_tiles_do_not_retain_previous_geometry` pins the clear
against preceding geometry in the same pooled allocation.
`closed_form_path_fill_fits_without_ssaa_attachments` and
`clipped_out_ssaa_path_needs_no_tile_or_mask_allocation` pin these routes.
`rounded_rect_route_quality` compares direct and SSAA rounded rectangle fills
against independent geometric area coverage under fractional, scaled, rotated
and translucent drawing in the painter readback table.

A shadow of a path no analytic instance fits is a `DrawItem::PathShadow` of its
own (ADR-0428): the analytic instance's sigma, offset and alpha, blurred at
replay over a tile of the shadow's visible part padded by three sigma and a
pixel, so every tap of a visible pixel lies inside it. A sigma above
`MAX_SIGMA_TEXELS` runs at a coarser texel, and the composite applies the
recorded clip and scissor. Its three pipelines are a deferred entry of the
worker's list (`DeferredPipeline::PathShadow`).
`a_star_shadow_matches_a_gaussian_convolution_in_every_quadrant` and
`a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle` pin the
result against a convolution and against the analytic instance.
`degenerate_rounded_paths_preserve_contour_coverage` compares negative and
oversized radii against the same public path commands without a shape hint.

`src/` groups its modules by concept: `device/`, `surface/`, `pipelines/`,
`filters/`, `layers/`, `frame/`, `record/`, `replay/`, `resources/`, `graph/`
and `scene3d/`, each group's root file stating what it holds. The entry points
(`gpu_context.rs`, `headless.rs`, `executor.rs`), `painter.rs`, `replay.rs`,
`resources.rs`, `graph.rs`, `scene3d.rs`, `blit.rs`, `shaders.rs`, `error.rs`,
`testing.rs` and `tests.rs` stay at the root.

| Concern | Files | What lives there |
|---|---|---|
| Entry points | `gpu_context.rs`, `gpu_context/`, `device/adapter.rs`, `surface/factory.rs`, `surface/slot.rs`, `surface/present.rs`, `headless.rs` | `GpuContext` (one instance, device and painter shared by every slot, ADR-0305 §1; each slot's external textures kept apart, since each presentation mints its own `TextureId`s, uploaded only when the slot draws (a frame that wrote and submitted nothing flushes the writes, since `write_texture` holds staging memory until a submission), lent to the painter for the slot's frame and uploaded again on a rebuilt device; `bootstrap` probes the backends over the host's `DisplayConnection` and the first window, and the raster executor's backend); `SurfaceFactory` (the owner thread's `!Send` maker of `PendingSurface`s on the context's instance, which refuses a target on another display before wgpu sees it, §2); `WindowSlot` (a window's surface, configuration, frame protocol and recovery inside the context; it attaches unconfigured and its first size configures it, and a surface still lost after a reconfigure is dropped for the owner to replace through the factory and `Restore`, never made again by the executor); the acquire and present path of a window slot (`surface_present`, its escalation pinned GPU-free through the `SurfaceAcquireBackend` seam); the adapter and negotiated device a probed backend attempt asks for (`adapter`, with `GpuCapabilities`); `HeadlessRenderer` (a context with one offscreen slot, rasterising a tree to RGBA8 bytes) |
| Window ownership | `surface/target.rs`, `surface/lease.rs`, `device/adapter.rs` | The owned `'static` handle source a surface is created over; the lease that pins surface-before-target drop order; adapter/device acquisition policy |
| Frame walk | `layers/walk.rs`, `layers/dispatcher.rs`, `layers/dispatcher/`, `layers/offscreen.rs`, `layers/compositor.rs` | Iterative layer traversal; per-variant lowering of `Layer`; `DrawCommand` → painter routing; offscreen layer rendering and compositing; save/restore layer state |
| Recording | `painter.rs`, `painter/`, `record/batches/`, `record/command_ir.rs`, `record/command_ir/`, `record/state_stack.rs`, `record/cache.rs`, `record/recency.rs` | `FramePainter` (per-frame coordinator), `DrawBatcher` (per-primitive record methods), the Command IR they write, the transform/clip stacks, the recordings of unchanged chunks kept across frames and the recency order they are evicted in |
| Replay | `replay.rs`, `replay/`, `pixel_space.rs`, `pipelines.rs`, `pipelines/{variants,set,library,deferred,unit_quad,textures,warmup,store}.rs`, `record/instancing.rs`, `record/vertex.rs`, `shaders.rs` | Command IR → wgpu encoding; the root-pixel and attachment-texel rects a scissor passes through; pipeline caching keyed by blend/coverage state; the one seam that creates and counts a pipeline, the worker that builds a format's key space ahead of its frames and the pipeline cache kept between runs (ADR-0420); instance layouts; WGSL |
| Offscreen effects | `filters/`, `layers/image_filter.rs`, `pipelines/effects.rs`, `pipelines/fragment_program.rs`, `replay/ssaa.rs`, `replay/path_shadow.rs` | Ordered shader masks, separable Gaussian and Dual Kawase backdrop/image blurs (`filters/blur.rs`), morphological dilate/erode (`filters/morphology.rs`, preserving HDR `Rgba16Float` channels above `1.0` under `erode`), the affine and projective resample a transform image filter and a transform layer with a perspective row lower to (`filters/resample.rs`, its camera-plane-clipped bounds in `filters/resample/homography.rs`; the layer's plane map in `record/plane_map.rs` and its group in `painter/projective.rs`, ADR-0437), colour matrices, 1D and 3D hardware-interpolated colour LUTs (`filters/lut.rs`), Naga AST- and host-layout-validated WGSL `FragmentProgram` shaders (`pipelines/fragment_program.rs`), dst-read blends, supersampled path AA over pooled textures, and the blurred shadow of a path no analytic instance fits (`replay/path_shadow.rs`: an `R8Unorm` silhouette mask, two Gaussian passes and a tinted composite on the frame graph, ADR-0428, ADR-0429); the filter encoders take a source view and the targets the frame graph bound, for image filters, layer filter chains and backdrop reads alike, and clip masks, SSAA tiles and an advanced blend's backdrop copy still take pool textures (`layers/image_filter.rs` replays an image filter, `layers/offscreen.rs` a layer and an advanced shape, `painter/backdrop.rs` a backdrop read through the `BackdropGeometry::plan` the lowering shares) |
| Render graph & 3D | `graph.rs`, `graph/{node,compile,transient,frame}.rs`, `scene3d.rs`, `scene3d/{uniforms,pipelines,resources,batches,bindings,dfg,frame_data,lighting,pbr,recording,ahead,cards,record}.rs` | `RenderGraph` DAG (declaration-order schedule with RAW/WAW/WAR edges, dead-pass culling, empty `Clear` pass folding, exact-descriptor transient aliasing, TBDR `StoreOp::Discard`, ADR-0414); `FrameGraph` (`graph/frame.rs`) lowers each frame's image filters, path shadows, layer offscreens and their filter chains, advanced-shape foregrounds and backdrop reads (their group snapshots and copies on `PassKind::Copy`), nested ones included, onto one such graph before replay and hands replay each pass's target and operations by `StageId` (ADR-0429); `Scene3d` (`3D-in-2D` MSAA 4x + `Depth32Float` Cook-Torrance GGX PBR + lazy directional PCF shadow map + live 2D surface textures: a `SurfacePicture`, or a `MeshSurface` layer subtree the record walk diverts into an isolated recording keyed by its `MeshSurfaceId` and the bound material takes by that id, `painter/mesh_surface.rs`, ADR-0438) and `CardScene3d` (`2D-in-3D` `4x4` `Mat4` projective `Card3d` quads with shared `Depth32Float` Z-testing, McGuire-Bavoil `WBOIT`, and `ClipChain` group compositing); a top-level `Scene3d` is prepared before the walk into a `Scene3dRecording` of owned handles (`scene3d/recording.rs`) and recorded on the encode worker, its buffer placed after its live surfaces' and before the walk's (`scene3d/ahead.rs`, ADR-0432); its instances sharing a mesh, a material binding, a face mode and a blend class draw as one batch, one `draw_indexed` per pass over their records in a per-instance vertex buffer (`scene3d/batches.rs`), each scene writing its uniforms and instance records as one region of a frame buffer that persists across frames (`scene3d/frame_data.rs`), its bind groups kept across frames and keyed by the resources they name (`scene3d/bindings.rs`), and its translucent instances composited through the same WBOIT targets and resolve as the cards (ADR-0434); the PBR pass walks at most eight point and spot lights from the scene uniforms and shades the environment from nine spherical-harmonic radiance coefficients, its specular scaled by a split-sum DFG table precomputed in the repository (`scene3d/dfg_table.bin`) and uploaded once with the fallback textures (`scene3d/{lighting,dfg}.rs`, ADR-0435) |
| Presentation blit | `blit.rs`, `blit/` | Cached intermediate-to-surface copy, independent of layer effects |
| GPU resources | `resources.rs`, `resources/texture_pool.rs`, `resources/texture_cache.rs`, `resources/mipmap.rs`, `resources/buffer_pool.rs`, `resources/uniform_pool.rs`, `record/path_cache.rs`, `resources/external_textures.rs`, `resources/external_textures/import.rs`, `resources/atlas.rs`, `resources/glyph_atlas.rs`, `record/tessellator.rs` | Pooling, caching (newly uploaded textures start marked used for their upload frame, `TextureKey` separates `mipmapped` standalone entries from 2D atlas entries so both representations coexist within one frame and across `RecordingCache`, and `FramePainter::end_frame_maintenance` syncs `GpuReplay` bind-group epochs), premultiplied GPU mipmap generator (`resources/mipmap.rs`) and KTX2 `BC1`/`BC3`/`BC7`/`ETC2`/`ASTC`/`RGBA8` uploads (`ktx2_native_format`: `BC1` RGB as `Bc1RgbaUnorm` where no block selects transparent black, ADR-0431), `StagingBelt`-staged vertex and index buffers (`buffer_pool.rs`), `queue.write_buffer` sub-allocated uniform ring buffers and `@group(2)` `ClipTable` uniform buffers (`uniform_pool.rs`), the 2-page glyph atlas (`R8Unorm` mask and `Rgba8Unorm` colour / `COLRv0`/`COLRv1` / bitmap / 3-channel MSDF with premultiplied colour-glyph bilinear filtering, ADR-0413), and the `lyon` tessellator adapter |
| Raster protocol | `executor.rs`, `executor/`, `device/worker.rs` | `RasterExecutor` (ADR-0305 §3–§6, §8 for the device request a worker answers under a `DeviceRequestId`): slot ids the owner mints, the closed commands, each slot's inbox (a mutex held only to swap values; the device record has another) and settlement ring, the inline step and the raster thread (`RasterExecutor::spawn`, `ExecutorHandle`, a doorbell every send rings, a deadline-bounded wait for an attach's answer, a detach and a stop, each settlement marked when a call on its slot panicked since the previous one and the owner has not taken the panic, a panic held in place of a refusal), and `RasterBackend`, its GPU-free seam; `PresentOutcome`, what a frame became; per-frame `RasterCounters` (with `inbox_wait_us` and `raster_cpu_us`), carried on `FrameOutcome::counters`; a frame's GPU time (`flui_foundation::GpuFrameTime`), which `RasterSender::drain_gpu_times` hands the owner |
| GPU frame time | `device/timer.rs`, `device/pass_profiler.rs` | `FrameGpuTimer` (ADR-0388): per slot, one timestamp query set holding a ring of three frame pairs around a frame's encoder, read back after the GPU finished (a dropped map callback reclaims the entry with a fresh readback buffer); `GpuPassProfiler` (`PassTiming`): per-render-pass GPU nanoseconds through `RenderPassTimestampWrites` over one shared double-buffered query set, off by default (no query set and no `map_async` until armed) and armed only by `HeadlessRenderer::set_pass_profiling`, whose `take_pass_timings` reads the newest profiled frame; without `TIMESTAMP_QUERY` an armed profiler records each pass's label with no duration |
| GPU work tally, encode worker | `frame/encoder.rs`, `frame/encode_worker.rs` | `FrameEncoder`, the command encoder a frame records into, which holds the frame's finished buffers in submission order (`FrameCommands`): `split` finishes what was recorded and continues in a fresh encoder, `insert` places a buffer another thread recorded at a split's position, and the work it tallied joins the frame's; `EncodeWorker`, a painter's thread that records a `SideRecording` into its own encoder and finishes it, answered by ticket in dispatch order, with a caught panic resumed on the replaying thread (ADR-0432); and `CountedPass`, the render pass it begins: every render pass, pipeline bind, bind group bind, draw, texture copy and clip mask of a frame is tallied into `flui_foundation::GpuWork` (a clip mask through `FrameEncoder::begin_clip_mask_pass`), which `flui_foundation::RasterCounters::gpu` carries to the engine's gate tests, settled frames, `flui.frame` telemetry, `FrameReport` and `flui-devtools`. `wgpu::CommandEncoder::begin_render_pass` and `copy_texture_to_texture` are disallowed methods (`clippy.toml`), so no pass or copy escapes the count; the GPU timer's timestamp passes go through `FrameEncoder::untallied` and are not counted |
| Damage | `frame/damage.rs`, `frame/region_cost.rs`, `frame/retained_target.rs`, `frame/protocol.rs` | The damage accumulator, a `Region` (ADR-0061, ADR-0304 §5), `plan_frame` (where a frame renders), `frame/region_cost.rs` (whether a partial frame redraws its region in one pass per rect or one under its bounding box, by their predicted cost, ADR-0304 §9), `begin_partial` (a pass's scissored clear), the retained target a partial frame repaints into (ADR-0087 §4), and `FrameProtocol`, the plan-to-GPU sequence the renderer and the readback capture share |
| Test support | `testing.rs`, `surface/target.rs`, `tests.rs`, `tests/` | The `testing` kit (`ScriptedSlots`, a `RasterBackend` without a GPU, and `noop_surface_factory`); device acquisition, staged readback, the CPU blender oracle, and the readback suites (`cfg(test)`, most under the `testing` feature), which compare frames with `flui_painting::pixels::compare_rgba8`; the `golden` target (`tests/golden/`) and its references (`tests/goldens/`) |

`wgsl_bindgen` generates the uniform-layout wrappers for the filter shaders
into `OUT_DIR` from `build.rs`; each `<filter>/generated.rs` is the committed
`include!` shim plus the `const` layout assertions that fail the build if the
generated struct drifts from the hand-written one.

Retained presentation copies texture bytes directly when the concrete surface
supports COPY_DST and matches the candidate's format and extent. Other targets
use the existing nearest-neighbour shader blit, including format conversion and
scaling. The presentation step keeps DeviceDomain admission and queue ordering;
candidate promotion still follows successful submission (ADR-0100).
`retained_presentation_preserves_bytes_and_fallbacks` exercises both routes with
RGBA/BGRA, sRGB, transparency, differing sizes/formats and missing copy usages
in the painter GPU readback table. Its private seam supplies otherwise
inaccessible surface capabilities; partial-frame readbacks also use this
presentation step through the production FrameProtocol.

FrameProtocol records seed, clear, ordered content and presentation into one
frame-owned encoder and submits once. Candidate and seed-source charges join
the painter's prepared ownership until GPU completion; candidate promotion
follows successful admission and submission. A cleanup guard finishes painter
maintenance once on success, error or unwind, after abandoning unsubmitted
commands. `retained_frame_submits_once_and_recovers_without_changing_committed_pixels`
uses the production capture protocol with a private one-submission quota and
checks direct, full, partial and failed-frame recovery against actual pixels.

`SurfaceBlitter` caches only the intermediate-to-surface presentation blit.
Shader masks and backdrop filters use ordered painter IR and the shared layer
recorder. The `offscreen_resource_cache` benchmark exercises public layer captures
(including GPU completion and RGBA readback), with pixel preconditions before timing.

---

## Caller-owned frames

`FramePainter` is crate-private; `flui_engine::testing` re-exports it under
`testing`, for the benches and the warm-path allocation test. Those callers
check `begin_frame`'s result before recording, may flush with `render_to_view`
several times, then call `finish_frame` once after the final encoder submission
(or after discarding an encoder on error). The window renderer retains its
existing private multi-pass calls.
The public frame owns the device-domain submission scope until `finish_frame`;
retiring intermediate submissions does not renew its cumulative work allowance.
Nested begin is rejected. Internal child painters reset recording inside their
owner's existing scope instead of opening another frame.
The default prior-work backlog window is checked before opening the scope. Its
64-submission threshold is independent of a frame's cumulative allowance, which
derives from prepared object and CPU metadata budgets. Submission bookkeeping is
charged through completion. Native admission first polls nonblockingly so rejected
frames cannot starve completion callbacks; browser progress uses its event loop.
Recoverable failure publishes reliable retry debt to the application and UI runtime
(ADR-0101), while an impossible frame footprint remains a terminal error.

## One frame

```text
Scene (flui-layer)                the retained version (a hand-built tree is
    │                             made one by Scene::new)
    │
    ▼
WindowSlot::present               plans the frame from its damage (skip, direct,
    │                             or into the retained target), acquires the
    │                             surface texture, clears (in full, or inside each
    │                             pass's rect), walks the scene per pass (layers::walk,
    │                             explicit stack); a retained frame is blitted
    │                             to the surface texture at the end
    ▼
LayerDispatcher::enter_layer      one exhaustive match over Layer on enter, and
    │          and ::exit_layer   one on exit; walk::record_scene records
    │                             BackdropFilter, ShaderMask, Follower and
    │                             MeshSurface itself
    ▼
LayerDispatcher                   routes each DrawCommand { transform, op }
    │                             to the painter under that transform and
    │                             owns the clip/opacity discipline
    ▼
FramePainter (record)             DrawBatcher writes the Command IR:
    │                             DrawSegment + draw_order: Vec<DrawItem>
    ▼
GpuReplay::submit (replay)        ordered Command IR → render passes
    │                             DeviceDomain owns each queue submission
    │
    ▼
present                           the pre-present hook runs only for a frame
                                  that will present, and before it does
```

A slot's frame is synchronous and single-threaded on the executor's one
mutator; the only `async` in the crate is at the acquisition edges
(`GpuContext::bootstrap`, a device rebuild, `HeadlessRenderer::try_new`), because
wgpu's adapter and device requests are.

### Record/replay boundary

Two IRs sit in a strict producer/consumer chain (governing decision:
[ADR-0006](../../docs/adr/ADR-0006-c-ir-record-replay-seam.md)).

| Level | Types | Written by | Read by |
|---|---|---|---|
| Scene IR | `flui_painting::DisplayList` / `DrawCommand { transform, op: DrawOp }` | the widget tree's `Canvas` | `LayerDispatcher` |
| Command IR | `record::command_ir::{DrawSegment, DrawItem}` | `DrawBatcher` (`record/batches/`) | `GpuReplay::submit` (`replay/`) |

Recording appends typed `DrawRun` ranges in painter order. Sealing consumes the
mutable segment into `SealedSegment`; nested filters, opacity, advanced shapes
and SSAA carry the same read-only boundary. Replay remaps an independently
charged scratch copy when an offscreen coordinate system requires it. Gradient
tables and viewport uniforms are immutable per encoded flush, and buffer-pool
slots stay distinct until the frame's encoders are submitted or discarded.

`RecordingBudget` bounds requested arena capacity and live element count for a
painter recording session. It is a value the recording segment owns: a sealed
segment hands it to its successor (`RecordTarget::seal`, the one seal of the
open segment, which takes the successor from `SegmentPool::successor`), and an
isolated segment hands its charges and first failure back to the parent on
every exit: the batcher records one only through `DrawSegment::record_sibling`
or `try_record_sibling` (a discarded sibling hands back only its failure), and
the painter's isolated surface returns its budget when it closes, so the frame
has one cap. Admission precedes growth; the first failure stays latched until
a new frame. It excludes allocator slack, `DrawItem` container metadata, Lyon
output, caches, image decoding and separate painters, and the replay copy of a
supersampled path (`RecordingBudget::replaying`, which charges nothing): the
path is charged once, when it is recorded, and its replay holds only the
vertices and indices that recording charged. `DeviceDomain` separately
admits the listed prepared GPU payloads and retains submission charges until
callbacks. Neither quota is a whole-process memory or physical VRAM limit.

`RecordingCache` (`record/cache.rs`, ADR-0304 §9) captures a chunk's
recording only on the second frame that draws it under one key, as Flutter's
raster cache admits a picture after `access_threshold` frames: a chunk drawn
once, every chunk of a first frame and content that changes each frame, is
recorded and never copied (`a_chunk_drawn_once_is_not_captured`). Until then
its key is a candidate (`record/cache/admission.rs`): at most 4096, in a
`RecencyList` by last draw and found through a `TalliedMap`. When the table
is full a new key displaces the least recently drawn candidate if that one
was drawn on an earlier frame, and is not tracked if it was drawn on this
one; a frame's end takes out up to two candidates it did not draw. A draw
costs a few steps, a frame that draws more keys than the table holds admits
the first ones on their next draw (`the_candidate_table_stays_bounded`), and
keys drawn after the churn of earlier frames are tracked and admitted while
it goes on (`stable_keys_are_admitted_under_churn`); a frame whose first
4096 new keys come before a repeated one leaves that one untracked. The
candidates of a lineage no target draws age out the same way. An epoch
advance drops the candidates with the recordings, and an admitted capture
that is refused starts its key over. The cache keeps the recording of a
chunk that stayed one fragment of the open segment: no external texture, no
draw item, layer or clip of its own, every glyph it asked for placed, recorded
Ok under a finite affine transform whose translation is below 2^23.
`RecordingKey` holds the chunk's `ContentVersion`, the transform's bits
(`RasterKey`: the linear part and the fraction of the translation, so a chunk
moved by a fraction of a pixel records again), what the IR bakes from outside
the chunk (`AmbientKey`: the target's size, which a fill of the whole target
records) and the painter's `ResourceEpoch`. The scissor, SDF clip, clip chain
and opacity the chunk is entered under are not in it (ADR-0306 §2; a
translucent layer records into its own group and is composited at replay). The whole pixels of
the translation are the `PixelOrigin` a recording keeps: a chunk moved by whole
device pixels hits when the fraction of its translation keeps its bits, as a
translation on a dyadic grid (whole or quarter pixels) does at every magnitude
below 2^23; a non-dyadic fraction can round to other bits as the translation
crosses a power of two, and that move records again. The splice adds the
difference to every device position the recording holds (`record/pixel_shift.rs`, one
exhaustive destructure per instance type and for tessellated vertices). Text
on the device grid is placed from the `PixelFrame`'s whole pixels and, apart,
an offset of the rest frame's fraction plus the scaled position of the
paragraph (`ShapedRun::placed_glyphs`), the bits the recording key holds, so a
replay places the glyphs a fresh
recording at the new origin does while the paragraph is drawn under the
chunk's own translation; under a translation pushed inside the chunk, which
is composed at the device magnitude, a glyph at a rounding boundary can land a
bin or a row away. A recording holds no clip chain, and it culls no glyph:
a chunk captured for the cache records every glyph it places
(`GlyphCull::None`), whatever its entry scissor hides. The splice gives it
the entry's clip chain, scissor and SDF clip, leaves out the glyphs wholly
outside the entry scissor by the rule recording culls with
(`batches::outside_scissor`), shortening the runs and regions that held them,
rebases every arena offset onto the segment as it stands, runs the merge
rules on its first element and on the run and tessellated batch after one
the cull emptied, skips the glyph pass when the entry scissor holds the
recording's grid glyphs (`GridExtent`), and
charges the frame's `RecordingBudget`. A kept chunk opens no clip of its own,
so each of its regions held the entry scissor alone and takes the new
entry's; one recording serves a chunk scrolled under a fixed clip that cuts
it (`scroll_one_row_under_fixed_clip`) and a chunk drawn under two clips
(`a_chunk_under_two_clips_draws_each_from_one_recording`). Whatever moves texels a recording
names (a glyph slot evicted or dropped, a glyph-atlas reset, a font-source
switch, an image evicted, the image atlas reset, a reclaim) advances the epoch,
which drops every entry, as a raster panic does (ADR-0304 §10). The target
format is not among them: no recording names a pipeline. A hit marks its glyphs
used for the frame (`GlyphAtlas::retain`), and a glyph gone since is a miss.
Entries over 64 MiB, or past two per chunk, are evicted least recently
rastered first. Each entry is boxed in a `RecencyList` (`record/recency.rs`) in the
order it was last rastered, and two indexes name its place: one by content
version, one by lineage. Both are `TalliedMap`s (`record/tallied_map.rs`), which the
cache reaches only through methods that count, in a test build, every entry
they touch, as the list counts every node. A frame's eviction takes the oldest
and touches no entry it keeps, whatever the cache holds
(`a_cache_over_its_budget_looks_only_at_what_each_frame_evicts`,
`an_eviction_looks_only_at_the_recordings_it_evicts`). A content version
compares equal only within its lineage, so once no target draws a lineage
(`DrawnLineages`: each slot that drew it detached or draws another scene
owner's version, or the headless capture drew another) its entries are dropped in that
frame through the lineage index, at the cost of the entries dropped
(`a_lineage_no_target_draws_drops_its_recordings`,
`a_slot_that_draws_another_owners_version_drops_the_first_owners_recordings`,
`a_renderer_frame_of_another_owners_version_drops_the_first_owners_recordings`).
The slots of a `GpuContext` note their lineage in the context, which shares one
painter; the headless capture, which owns its painter, notes
its own in `FrameProtocol::plan_scene`. An entry is charged its recording's
bytes, its node in the list and one place in each index, but not the slack
of the indexes (spare hash slots and keys, spare `Vec` room), a few tens of
bytes more per entry; a cache an epoch, a reclaim, a lineage drop or an
eviction empties lets go of the room of all three
(`a_cache_emptied_lets_its_room_go`).
A `Full(DamageOff)` frame, a window's or an offscreen slot's, does not read the
cache. Bytes are counted by the capacity a recording holds, which a capture
allocates to its length.

The cache's evictions and the pipelines compiled on the frame path are the
work of the painter every slot of a context shares, so one record per context
holds them (`PainterReports`, `frame/painter_reports.rs`): totals that only
grow, and the totals the previous report counted. `WindowReport::of` decides
what a window frame reports, for `GpuContext::draw_window` and the headless
capture alike: a frame of which a pass committed and whose counters the
executor delivers on its settlement (`PresentOutcome::delivers_counters`, the
condition the executor asks too) reports the difference, with the cache's
bytes and the atlases' occupancy as they are then, and making that report
moves the baseline. A skipped frame reports zero and leaves the baseline; a
frame that fails or unwinds, one whose re-present was not shown and a scene
lent outside the frames report nothing. Their work is in the next report. A
settlement its window never drains (the window closed first) loses the work
of the report it carried. A painter an unwound frame tears down hands its
counts over first, and a device rebuild starts the record again. A frame's
own counts (the walk, the recording, the GPU work) are the sum of its passes:
a re-present after a suboptimal present is a second pass of the same frame
(`FrameProtocol::begin_frame`).

The Scene IR remains GPU-free and names logical `TextureId`s. At engine lowering,
an external draw captures an immutable allocation lease: view, validated
interpretation and weak device-domain owner. Replacing or unregistering that ID
cannot redirect an already recorded draw. A later lowering resolves the new
allocation. The lease does not snapshot texels: ordered producer writes to the
same allocation remain visible to subsequent GPU execution.

Command IR carries cloneable external leases but no `PooledTexture`; offscreen
pool slots are still acquired at replay and returned by their non-cloneable
owners. Recorded, remapped and submitted references retain imported allocations.
Managed submission transfers leases and their bookkeeping charges to completion;
CPU `finish_frame` is not evidence of GPU completion. The weak domain stamp avoids
a queue/callback/domain cycle and checks engine routing, not raw wgpu provenance.

A producer's surface (ADR-0444) reaches the same registry without an upload: the slot
imports its planes as textures of its device (`resources/external_textures/import.rs`, the
crate's one use of `wgpu::hal` on producer memory), and the allocation holds the surface's
`SurfaceAccess` beside them, declared after the planes so the textures are released first.
Every lease of that allocation therefore holds the access, and the producer's `ended` callback
runs when the last one drops: after the completion of every submission that sampled the
surface, or at once for a surface replaced, retired or refused before a frame drew it. A slot
that imports writes nothing to the queue (`KeptTextures::prepare` answers `false` for it). A
two-plane Y'CbCr surface is an `R8Unorm` and an `Rg8Unorm` texture drawn through one pipeline
(`pipelines/external_yuv.rs`, `shaders/texture_yuv.wgsl`), whose matrix and range are a
uniform written at the buffer's creation; the pipeline is one entry of the deferred list
(ADR-0420).

`FramePainter` is a coordinator, not a recorder: it holds `GpuStateStack`
(transform / scissor / SDF-clip stacks), `LayerCompositor` (save-layer
state), `GpuResources`, `PipelineSet`, the open `DrawSegment`, `draw_order`,
the `SegmentPool` and `GpuReplay`. Its `draw_*` methods field-split `self`
(`FramePainter::recording`) and hand `DrawBatcher` the narrowest disjoint
borrows it needs (a `RecordTarget` of the open segment, the draw order and
the pool, `&GpuStateStack`, …), never `&mut FramePainter`, so the borrow
checker is what keeps record logic out of the coordinator.

`GpuStateStack` stores transforms as `glam::Mat4`; the conversion from
`flui_foundation::geometry::Matrix4` happens once, in `FramePainter::transform`, which
`LayerDispatcher::with_transform` calls to install a command's matrix, and `Matrix4` does not
appear in `pipelines/` or `replay/`; in `record/batches/` only the image recorder names it. Direct `glam` is expected in the GPU
modules and kept out of the GPU-free ones (`executor`, `layers::routing`, `error`, `fonts`,
`superellipse`).

### Layer traversal is iterative and reads the scene in place

A window slot's and `HeadlessRenderer`'s walkers share the explicit-stack
traversal in `layers/walk.rs`, parameterised by a two-step visitor (`enter`
answers `Descend` or `SkipSubtree`; `exit` runs the node's post-children
cleanup). A Rust stack overflow is a process abort, not a panic, so one frame
per layer would take the render path down on a deep-but-valid chain;
`a_deep_chain_survives_a_small_stack` in `layers/walk.rs` pins a 10 000-deep
walk on a small stack.

A scene's retained `SceneVersion` is walked without building a tree
(ADR-0304 §9): each node is an offset at its placement, each effect entry its
layer over the entries under it, each chunk its recording, and each slot the
child node where it stands, in the order `SceneVersion::flatten` would build
(`a_version_walks_as_its_flattened_tree`). Each pass of a partial frame passes its
rect, the whole pixels its scissor admits, and a slot whose subtree cannot
reach it, or a chunk whose bounds cannot, is skipped
(`SceneVersion::subtree_cull`, which keeps the folded chains of the path it
walks, so a slot or a chunk costs the effects above it in its node and not
the depth of the tree), and the walk enters what the damage reaches
(`a_partial_walk_enters_only_the_boundaries_its_damage_reaches`,
`a_partial_walk_replays_only_the_chunks_its_damage_reaches`,
`a_partial_frame_of_a_version_draws_as_its_flattened_tree`). A boundary of
many render objects (a grid painted into one boundary) thus replays only the
chunks under the damage, not its whole recording. Backdrop inputs
of a version are closed by `SceneVersion::close_damage`, which reads only the
version's filtered nodes. A hand-built tree reaches the walk as the version
`Scene::new` makes of it (`SceneVersion::from_tree`), so the engine has one walk
and one damage closure.

---

## wgpu surface and backend features

| FLUI module | wgpu API surface |
|---|---|
| `gpu_context.rs` `GpuContext`, `surface/factory.rs`, `surface/slot.rs` | `Instance`, `Adapter`, `Device`, `Queue`, `Surface<'static>`, `SurfaceConfiguration`, `TextureFormat`, `PresentMode`, `CurrentSurfaceTexture`, `CompositeAlphaMode` |
| `painter.rs` `FramePainter`, `replay.rs` `GpuReplay` | `Buffer`, `RenderPipeline`, `BindGroup`, `ShaderModule`, `Texture`, `TextureView`, `Sampler`, render-pass descriptors |
| `blit/`, the filter pipelines | `RenderPipeline`, `BindGroupLayout`, `BindGroup`, `Sampler` over pooled textures |
| `pipelines/` | `RenderPipelineDescriptor`, `VertexBufferLayout`, `ColorTargetState`, `BlendState`; `Features::DUAL_SOURCE_BLENDING` gates the coverage-correct variants |
| `resources/texture_pool.rs` | `TextureDescriptor`, `TextureUsages` |
| `record/tessellator.rs` | none — the adapter over `lyon` |
| `resources/glyph_atlas.rs` | `Texture`, `TextureView`, `Sampler`, `BindGroup` for the 2-page glyph atlas (`R8Unorm` mask and `Rgba8Unorm` colour/MSDF); `etagere` packs them |

**Surface acquisition escalates.** `Outdated`, `Lost` and `Validation`
reconfigure and retry once; a surface still `Lost` after that is gone for
good, so the window slot drops it and its frame answers
`SurfaceReplacementNeeded`: the executor never makes a surface, and the owner
makes the replacement with its `SurfaceFactory` and sends it in a `Restore`
(ADR-0305 §2, §8). The escalation itself is the seam's
(`surface::present::acquire_surface_texture_with` over a
`SurfaceAcquireBackend`), which also keeps the obligation a failed
recreation leaves, so the next acquire recreates again before anything else
instead of skipping frames as if released; a slot's recreation cannot fail.
A frame acquired `Suboptimal` configures the surface right after it presents,
not before the next acquire, because it may be the last frame with damage and
a clean frame never acquires. The configure owes a full repaint the caller
never hears about, so the slot presents the same scene again at once.
That is once per episode: a surface still
suboptimal after it presents as it is until a `Success`. A release, a
restore and a device rebuild clear both obligations. `WindowSlot::present`
plans again after the acquisition, because a configure during it invalidates
the retained target a partial plan would read.
`acquisition_escalates_from_reconfigure_to_recreate` pins the table over a
scripted `SurfaceAcquireBackend`.

The Cargo features `vulkan`, `metal`, `dx12`, `webgpu`, `gles` are **additive
pass-throughs to wgpu's own backend features, not selectors**. Nobody
normally names them: the per-target dependency entries in `Cargo.toml` unify
the right backends into every build (`dx12` on Windows, `metal` on
macOS/iOS, `vulkan` + `gles` on Linux/Android, `webgpu` on wasm32),
and `device::backend::Family::order` decides at runtime which to try, preferred
first (ADR-0244 §1): Vulkan then GLES 3.0, WebGPU then WebGL2 (under `webgl2`), Direct3D 12
then WARP, Metal alone. Each attempt gets an instance of its own for that one
backend, because a combined mask does not retry (on the web wgpu commits to
WebGPU as soon as `navigator.gpu` exists). The chosen backend is logged once
(`GPU backend selected`); when none answers,
`Error::NoSupportedGpu` names each one tried with its reason.
`WGPU_BACKEND` narrows the order, which is how the suites run on the
fallback. Gradient stops live in a texture, not a storage buffer, because
GLES 3.0 and WebGL2 have no storage buffers in a fragment stage. Enabling two
compiles both; no source in this crate cfg-gates on them. `webgl2` is not one of
them but the web's fallback, which an application names (ADR-0404): it builds
wgpu's GL backend for wasm32 (`wgpu/webgl`) and puts the WebGL2 attempt in the
web order, so without it the module carries no GL backend and asks WebGPU alone. The
`compile_error!` guard in `lib.rs` covers the invalid pair: wasm32 with
atomics while `fragile-send-sync-non-atomic-wasm` is on. The per-target
entries must stay non-optional — an `optional = true` there leaves wgpu with
no backend at all, and every
`Instance::new` panics; the ordinary test suite catches that, `cargo hack
check` does not.

`testing` gates the GPU readback/oracle suites and the bench scaffolding they
share (`SurfaceBlitter`, `PathCache` re-exports). It is off
by default, not part of the public API, and the same name and meaning as
flui-layer's and flui-rendering's `testing`. CI's `test` job runs
both the engine and facade readback suites with `FLUI_REQUIRE_GPU=1`, so
missing adapter/device initialization fails instead of silently skipping, and
`WGPU_BACKEND` pins the backend, which every test instance here reads. CI runs
the suites on Mesa's lavapipe (Vulkan) and, on main, llvmpipe (GL); the nightly platform runs
run them on Metal (`macos-latest`) and on D3D12 through WARP (`windows-latest`); hardware
drivers stay local runs.

---

## Ownership and thread safety

`flui-engine` runs on the render thread; one worker builds each format's pipelines
on the shared device ahead of the frames that draw with them (ADR-0420 §2), and another asks
for a lost device's replacement (ADR-0305 §8). No `Arc<Mutex<_>>` guards any
engine subsystem, and none should come back; every
shared handle is a wgpu ref-count.

| Site | Type | Ownership |
|---|---|---|
| `GpuContext::domain` | `Arc<DeviceDomain>` over wgpu's `Device` / `Queue` | wgpu's own ref-counted handles, shared with the painter, the offscreen blit and the pipeline warm-up |
| `WindowSlot::lease` | `SurfaceLease<wgpu::Surface<'static>>` | Owned. The lease keeps the presentation target alive as long as the surface exists, and drops the surface first; a released lease never gets a surface back, so a restored surface arrives in a lease of its own from the owner's `SurfaceFactory` |
| `GpuContext::painter` | `Option<FramePainter>` | Owned outright; every slot records and replays with it, one at a time |
| `GpuContext::slots` | `SlotTable` of `SlotRecord`s, indexed by the `SlotId` the owner minted | Owned. One record per attached slot holds its target (an offscreen texture, or a `WindowSlot` and its lease), its kept external textures, its frame GPU timer and its unread counters, reached only under the id's own generation. A detach takes the record out, drops its target first and runs every later step even when one before it unwound, resuming the first panic at the end: the executor reports the slot detached even when the detach panics, so no surface, lineage or bind group of the slot outlives the call (`a_detach_that_unwinds_has_released_the_slots_surface`) |
| `GpuContext::_one_mutator` | `PhantomData<Cell<()>>` | Makes `GpuContext: !Sync` by declaration rather than by whichever field happens to be `!Sync`; pinned by `assert_impl_all!(GpuContext: Send)` / `assert_not_impl_any!(GpuContext: Sync)` |
| `GlyphAtlas::_one_mutator` | `PhantomData<Cell<()>>` | Makes the glyph atlas `!Sync` by declaration; `TextAtlas` is pinned `Send` and not `Sync` beside it, and `TextureAtlas` likewise (it is `!Sync` through its `IdMint`), so one thread uses each atlas at a time (ADR-0091 §4) |
| `TexturePool` | directly owned inventory (`Vec<GpuTexture>`) | Single-mutator inventory with zero locks; finished `PooledTexture` handles return explicitly through `TexturePool::release(&mut self, tex)` |
| `GpuContext::requested` | `Option<DeviceWorker<(Adapter, Device, Queue)>>` over an `mpsc::Receiver` | Owned. The worker asks the adapter for its device and hands the answer, or the payload of its panic, over once; it is deliberately not joined, so a driver that hangs holds no owner: dropping the request (a newer one, an adoption, the context's retirement) leaves the worker to drop its device when it finds nobody to take it, and an answer already handed over is dropped with the request, on the dropping thread |
| `GpuContext::warmup` | `Option<PipelineWarmup>`: a `JoinHandle<()>`, an order `Sender` and a `Receiver<Warmed>` | Owned. The worker holds its own `Arc<DeviceDomain>`, takes orders (a format, a `WarmupScope` and the answer the order names, a `WarmupStart`) and hands back a `PipelineLibrary` or a `PipelineSet` as a value: a copy of the set it keeps building, which `PipelineSet::absorb` merges into the painter's (ADR-0420 §2). Each frame orders what the context lacks of its format before it takes its painter, so a library or a set the context lost is ordered again and answered from the worker's copy. Shared with the worker: wgpu's handles, the `DeviceDomain`, whose loss flag it reads through the ledger's mutex before each list entry and each save, and the pipeline store's storage. Dropping the warm-up closes the order channel and joins the worker, which looks for the close before each order and each entry of its list, so the wait is for the set or the entry under way and the save after its hand-over, and no build outlives the context or the device a rebuild let go. A worker that panicked stays in the field, ended, and takes no order |
| `GpuContext::pipeline_store` | `Option<PipelineStore>`: a `wgpu::PipelineCache`, its adapter key and an `Arc<dyn Storage>` | Owned; cloned into the warm-up worker, which saves the cache after each set it hands over and before it waits for its next order. Every pipeline is created through it by `PipelineDevice::create_render_pipeline`, the one caller of wgpu's method (ADR-0420 §1); a `PipelineSet` keeps a clone of the cache handle for the pipelines a frame builds. A rebuild replaces it with a cold cache on the new device, unsaved from the lost one; nothing saves at retirement, since the runners stop admitting storage writes before the context drops. `Storage::publish` accepts the bytes before returning and writes them on the store's threads, so no save waits on a disk or takes a lock on the frame path |
| `RasterExecutor` shared state | one `Mutex` per slot inbox (`SlotInbox`); in `SharedState` (`executor/shared.rs`) one `Mutex` for the device's record, the atomics `health`, `sending` and `trim`, and the bounded `crossbeam_channel` lifecycle queue | The mutexes are held only to swap values and nothing that can run user code runs under them (`executor` module doc); the atomics take no lock, and the executor only `try_recv`s the queue and waits on no lock |

**Unsafe.** `#![cfg_attr(not(test), deny(unsafe_code))]` in `lib.rs`, and two
production exceptions, each with its own `expect`. `pipelines::store::create_cache`
creates the driver's pipeline cache from stored bytes, which wgpu offers only as
an `unsafe fn` whose precondition is that the bytes are ones `wgpu::PipelineCache::get_data`
returned on an adapter with the same `pipeline_cache_key`; the bytes reach it only
through the store's envelope, which names that key and carries a 64-bit `FxHasher` digest of
key and payload, so a torn, foreign or corrupted value is refused before wgpu sees
it, and the value lives in the application's own machine-local data directory.
The other is `surface::present::dxgi_frame_statistics`
(Windows only), which reads DXGI frame statistics from wgpu's DX12 swap chain
before each present, for the window's presentation report. wgpu hands the swap
chain out only through `Surface::as_hal`, whose precondition is that the
resource it exposes is not destroyed unless its guard is the last reference
and the GPU is done with it; the function destroys nothing, takes a counted
reference to the swap chain (`swap_chain()`), drops the guard before calling
`GetFrameStatistics` on it, and runs on the presenting thread between
presents, so no wgpu call on the surface overlaps it. Surfaces come from
wgpu's safe `create_surface` over an owned surface target
([ADR-0063](../../docs/adr/ADR-0063-the-renderer-owns-its-surface-target.md)),
and there is no manual `Send`/`Sync` impl. `deny` rather than `forbid` because
`wgsl_bindgen`'s generated wrappers declare an `unsafe fn from_raw` the crate
never calls and `allow` it locally. `surface/target.rs` uses test-only
raw-handle borrows for synthetic window and display handles.

---

## Mapping decisions

### Adjacent geometry shares a render pass

Ordinary tessellated and instanced runs replay in recorded order in one pass on
the same attachment. Texture runs and portable destination-reading coverage
remain pass boundaries. Tessellation invalidates the quad state cache: the next
quad restores vertex/index inputs, pipeline, secondary bindings and scissor.
`tess_merge_preserves_order_and_clip_boundaries` samples small quads before and
after clipped tessellation, including untouched pixels that catch oversized
geometry from stale vertex inputs. The painter GPU readback table also pins
gradient, glyph, blend, clip and offscreen semantics across replay.

### A frame owns one ordered GPU submission

Seed copies and clears precede replay's destination reads in the same encoder;
presentation follows all draws. Prepared charges and external leases transfer
together before the candidate is committed. Frame-local pools reset only after
the complete encoder is submitted or discarded. The private capture quota seam
pins this through
`retained_frame_submits_once_and_recovers_without_changing_committed_pixels`,
which reads direct, retained and partial output and the previous committed image
after an injected content failure. Its quota does not count readback submissions
outside the managed frame scope.

### Solid shader fills own the source RGBA

A `Shader::Solid` fill on a rectangle, rounded rectangle or circle takes its
whole RGBA from the shader and ignores `Paint::color`, alpha included, as every
gradient shader does. It is drawn as two identical gradient stops, so transforms,
captured clips and blend modes take the gradient routes, and save-layer opacity
stays a group composite.
`painter_solid_shaders_use_effective_colors_for_compositing` compares it with a
plain paint of the shader's color.

### Vertex colors and clip coverage own the source alpha

Supplied mesh colors replace `Paint::color`; an absent color array uses the paint
color. The shape fragment interpolates straight RGBA and then premultiplies it.
Every untextured `SrcOver` mesh uses alpha blending: clip coverage can make even
opaque vertex or paint colors translucent. Explicit fixed-function and advanced
blend modes retain their existing routing. Parent opacity remains a group
composite rather than mesh color baking.
`painter_vertices_use_effective_colors_for_compositing` reads back direct painter
and Canvas-recorded draws with uniform, mixed and zero alpha, opaque colors under
a contradictory paint, paint fallback, `Src`, `Clear`, `Plus`, `Multiply`, parent
opacity and ignored invalid input followed by a visible sibling. Its fractional
clip rows separately cover supplied opaque colors and opaque paint fallback,
requiring half-covered red over blue to preserve the destination's opaque alpha.
The optimized FXC row below exercises this same producer with analytic and mask
clips; its expected coverage depends on this blending contract.

### Shared clip helpers compile with optimized FXC

Shared clip coverage and rounded-superellipse distance helpers initialize their
results and use one return path. Fragment derivatives are evaluated before the
terminal discard. This preserves analytic membership and fractional coverage
while avoiding an optimized FXC fragment translation failure in the specialized
shape pipeline. The DEBUG instance flag skips FXC optimization and would hide
the failure, so the contract test runs without it.

`optimized_fxc_tessellated_clip_readback` runs inside
`surface_selection_and_layer_compositing_read_back_as_specified` on
Windows with an actual DX12 adapter, explicitly selected FXC and no DEBUG flag.
It records direct vertex meshes through the production scene and painter, checks
validation and internal error scopes, and reads pixels for unclipped, hard and
antialiased superellipse clips, nested masks, Src, Clear and reflection. The
helpers with early returns fail to compile under this configuration. Each case
creates its own painter, so the row does not cover painter state carried across
frames.

### Command transforms do not own clips

The dispatcher caches a command matrix separately from its ambient layer CTM.
Switching to another command matrix, identity, or a layer boundary restores
only the ambient CTM. A clip captures its geometry under the CTM at recording
and persists until its explicit state scope is restored; the transform cache
does not save or restore the clip stack. The public headless readback row
`command_transform_changes_preserve_captured_clips` in
`clip_layers_read_back_as_the_clip_contract_specifies` covers all current clip
shapes, same/different/identity command matrices, an ambient layer offset and
explicit save/restore. This fixes clip lifetime, not exact path clipping or
nested analytic intersections; those remain in the clip/effect implementation
plan.

Each display list dispatch opens and closes a state scope, so its local clips
and CTM do not escape into sibling pictures, and `dispatch_commands` is the only
way a command reaches a renderer. Within a list, a run of commands under one
transform entry installs its CTM once and is matched by the entry's address
before its value (ADR-0306 §5); that address is only compared while its list is
borrowed, because the scope flushes the installed transform at both ends and the
scene walk flushes it at every node. Command SaveLayer owns a state
scope as well as compositor state; RestoreLayer closes both. The same readback
family's `display_list_and_save_layer_scopes_own_their_clips` pins sibling
isolation, restoration after a clipped group and group opacity. These scopes
assume a balanced recorded list; they do not introduce an unwind containment
boundary or validation of malformed manually assembled command streams.

### External texture interpretation and allocation identity

Registration admits only one-layer D2, single-sample, texture-bindable
`Rgba8Unorm` or `Bgra8Unorm` allocations. The view selects mip zero explicitly.
Dimensions come from wgpu metadata. Duplicate registration and incompatible
replacement return typed errors before view creation and preserve the old entry.
Replacement preserves the descriptor; rebinding requires unregister/register.
Raw imports remain trusted: wgpu does not expose a device-provenance or destroyed
state query, and an external alias can still destroy its allocation.

Explicit per-draw filtering selects nearest for `FilterQuality::None` and
bilinear mip-zero sampling for Low/Medium/High. Resource-sampling draws use the
registered default. Straight, premultiplied and opaque alpha have separate
interpretation; opacity scales premultiplied RGB and alpha together.
Straight-alpha linear path premultiplies four mip-zero texel loads before
interpolation, then uses premultiplied compositing and clip coverage. Filtering
unmultiplied RGB and alpha separately would darken translucent edges and leak
hidden colors. Nearest, opaque and premultiplied sources use hardware sampling.
The current color contract is encoded sRGB blended in encoded space. SRGB views, linear-light,
wide-gamut and HDR inputs are rejected rather than silently reinterpreted.

The painter readback family
`painter_images_and_offscreen_results_read_back_as_specified` pins sampling,
allocation replacement, alpha, validation, first-error preservation and recovery.
Allocation identity is pinned, while producer writes to that allocation remain
visible. The engine's behavior tests cover nearest/linear overrides, transparent
texels with hidden RGB, half opacity, RGBA/BGRA sources, update/rebind after
recording, incompatible updates, competing errors and the next valid frame.
Shader-mask captures borrow their parent's external registry only while lowering
the child subtree; their cached painter owns no copied registrations. Captured
leases follow the same domain and completion protocol as direct draws. The
`surface_selection_and_layer_compositing_read_back_as_specified`
family pins masked external draws, replacement with a reused painter, resize
and recovery after a failed lookup.
Bindings reuse the actual pipeline layout within a frame and retain their quota
charge through cache ownership and submitted work. Imported GPU allocation bytes
are excluded from prepared-resource quotas; a managed producer factory and the
whole-engine ledger remain follow-ups.

### Decoded image source filters

Decoded image filters retain the original texture allocation and floating
parameters in `CachedImageDraw`. Each guarded mip-zero texel is transformed
before premultiplication, bilinear interpolation and Paint tint. Consecutive
draws batch only when texture, scissor, blend and effective filter agree.
`filters/image_source.rs` uses the generated uniform type and binding layout;
the standalone schema generates group zero, and image pipelines bind that
layout at group three, after viewport, source and optional isolation mapping.
Ordinary replay and portable coverage isolation both prepare the same filter.
`color_filter.wgsl` owns Mode, Matrix and gamma arithmetic shared with layer
effects. Matrix evaluation bounds intermediate arithmetic before rescaling;
GPU cancellation retains f32 precision and device subnormal behavior.
Nonfinite matrix coefficients omit the complete image operation.

`a_decoration_image_filter_preserves_fractional_alpha_before_modulation` checks
actual DecorationImage pixels, nonlinear filtering before interpolation and
distinct filters on one allocation. The
`painter_images_and_offscreen_results_read_back_as_specified` family pins
finite matrix cancellation and malformed matrix omission, coverage-weighted
source with independent clip coverage, and resource/device-limit failure followed
by a valid frame. Its preparation-failure row needs the private DeviceDomain budget seam:
target bindings fit but the filter uniform does not. Prepared bindings consume
quota before allocation; failure withdraws the scratch batch before returning.
Filtered pipelines require four bind groups and the generated uniform size;
these limits are admitted before lazy pipeline creation. A three-group device
refuses a filtered draw through `PreparedResourceLimit` and still renders an
unfiltered image in the following frame.
As with other encoding failures, the caller discards the encoder and finishes
the frame before retrying after resource retirement.

### Bounded gradient work and failed frame diagnostics

Linear, radial and sweep shaders store stops in a 2D `Rgba32Float` texture and
locate the active span with a 16-step lower-bound binary search (`stops.wgsl`).
Each draw accepts at most `MAX_GRADIENT_STOPS` (`4096`) stops, independently of
the recording memory budget; exceeding this returns `PreparedResourceLimit`
when rendering, never silent truncation. The `gradients_read_back_as_specified`
family covers multi-stop output, rejection of 100,000 stops for each kind, and
the next valid frame. This bound limits one fragment search, not total frame
work or a guaranteed GPU execution duration.

`painter_images_and_offscreen_results_read_back_as_specified` covers immutable
viewport bindings for resized offscreen-only flushes and cumulative public frame
submission limits after GPU retirement. Recording admission uses atomic counters
to preserve `Send` without a mutex in the successful recording path; exact-size
index batches charge once. The first failed admission remains authoritative.

A slot's frame is timed on the GPU where the device has `TIMESTAMP_QUERY`
(ADR-0388): `device/timer.rs` brackets the frame's encoder with two empty
timestamp passes and reads the pair back once the GPU finished, at the slot's
next frame. `a_slot_frame_is_timed_on_the_gpu_under_its_epoch` checks the time
reaches the backend under the frame's epoch;
`frames_that_never_submit_give_their_entries_back` checks that frames which fail
after recording, or unwind, return their query entries.

`HeadlessRenderer` is `Send` and `!Sync`, wrapping a `RefCell<Capture>` around
a `GpuContext` with dedicated offscreen slots (`Rgba8Unorm` for SDR and
`Rgba16Float` for HDR/float readback). Re-entrant `&self` calls on the same
renderer fail immediately with `FrameAlreadyActive`, distinct from transient
GPU backpressure; separate `HeadlessRenderer` instances own independent contexts
(`twin_renderers_tear_down_without_blocking`). Captures reuse the context's
`PipelineLibrary`, glyph atlas and resource pools across viewport resizes,
clip changes and recoverable recording errors. These caches live as long as the
renderer; the prepared-resource quota does not claim to bound every cache
allocation.
An invalidated partial source returns recoverable `MissingRetainedSource` before
taking the spare target; the invalid-target family checks the retry and quota.

Adjacent tessellated geometry merges only when the last recorded run is tessellated
and pipeline, scissor, resolved clip and contiguous index ranges match. A solid
draw between two paths is an ordering barrier. The painter readback family checks
this under a bounded budget and with intervening solids and different clips.

Warm path-cache draws stream recoloured, transformed vertices directly into the
recording arena. The normal, advanced-blend and SSAA paths consume the same
iterator contract, with isolated bounds computed from their admitted geometry.
`warm_path_cpu_record` measures the public recording consumer rather than the
borrowed cache lookup alone. `warm_path_recording_has_no_per_draw_vertex_allocation`
uses the existing isolated allocator binary to count warmed public draws, allowing
geometric arena growth but rejecting a temporary allocation per path.
`cached_paths_reconstruct_colour_and_transform` reads back a cache hit with a new
colour and translation through normal, SSAA and advanced blend routes.

Dashed strokes consume Lyon's lazy, scale-aware flattened path events rather
than a list of lines that loses contour boundaries. A closed contour includes
its implicit last-to-first edge; an unfinished dash ends before a disconnected
contour begins. Dash phase continues across contours using travelled length,
without counting the spatial gap. On a closed contour, on-dash coverage on both
sides of the starting point forms a join rather than two caps. One uninterrupted
dash becomes a closed Lyon path; separate first/last dash fragments are merged
through the seam, keeping their other pattern boundaries capped. A gap at the
seam remains a gap. Painter rows `uninterrupted_closed_dash_uses_miter_join`,
`exact_perimeter_closed_dash_uses_miter_join` and `wrapped_closed_dash_uses_miter_join`
compare the miter corner with a solid stroke. `closed_dash_gap_keeps_seam_open`
excludes a join where the pattern is off at the seam.
Lyon's point-sampling walker cannot replace
this iterator: a stroke also needs the corners between dash boundaries. Kurbo's
dashing iterator restarts phase at each contour, so adopting it would change this
existing phase contract rather than repair contour handling.
Column and segment lengths use `hypot` to avoid intermediate square overflow;
`tiny_finite_circle_scale_remains_visible` reads interior and exterior pixels
of a large local circle under a finite `1e-23` scale. Its device radius is about
ten pixels; the previous squared norm underflowed and degenerated the instance.
Non-finite dashed segment lengths refuse the draw before walking it.
`invalid_dashed_contour_recovers` checks finite endpoints whose raster-space
difference overflows, then a valid stroke. Invalid input contributes no partial
geometry. Large finite dash intervals bound the broken walk; debug Lyon would
reject its generated non-finite point rather than loop indefinitely.
A dash step must also advance its `f64` walker offset: a positive interval can
round back to the current offset on a long contour. Failure rejects the whole
stroke before further geometry is built. The public painter row
`dashed_intervals_that_cannot_advance_refuse_the_whole_stroke` checks a bounded
cycle that loses one small step, discards its visible prefix and then renders
the next ordinary dashed draw. This is a progress guarantee, not a bound on
total tessellation work; tessellator output remains outside recording quotas.
These choices prioritize numerical range; no throughput improvement is claimed
for the native `hypot` implementation.
`dashed_closed_contour_has_its_closing_edge` and `dashed_contours_do_not_bridge`
read pixels that distinguish both contour defects. The same painter family row
`dashed_curves_and_phase_follow_contour_length` checks curve shape and equivalent
positive/negative phase across disconnected contours.

The offscreen texture pool retains the most recently returned idle allocations,
evicting the oldest when its bounded inventory fills. A resized effect working
set therefore replaces obsolete dimensions and warms up again. Returning an
allocation never mutates an outstanding texture or a submitted command's wgpu
reference. `offscreen_pool_reuses_a_resized_working_set` in the painter readback
family checks allocation reuse after the previous dimensions filled the pool.

### Working-space blending and surface colour negotiation

2D shaders blend in extended-range sRGB-encoded space (`Color::to_rgba_f32_array`,
ADR-0256). `SurfaceColor` negotiates along `Hdr` -> `WideGamut` -> `Srgb8`
against the adapter's advertised surface formats and color spaces
(`surface/color.rs`). Plain 8-bit sRGB surfaces (`Bgra8Unorm` or `Rgba8Unorm`
paired with explicit `Srgb` presentation, preferring BGRA when both work) use
`OutputEncoding::Identity` and render directly without an sRGB texture view
that would double-encode values on write. Wide-gamut (Display P3) and HDR
(`Rgba16Float` extended-sRGB / scRGB linear, or `Rgb10a2Unorm` HDR10 PQ)
surfaces render in an intermediate working target and convert to the negotiated
gamut, transfer function and headroom in the presentation blit
(`present_transform.wgsl`, `OutputEncoding::Transform`).

This follows [wgpu's per-format surface capabilities](https://docs.rs/wgpu/30.0.1/wgpu/struct.SurfaceCapabilities.html)
and [explicit presentation color-space contract](https://docs.rs/wgpu/30.0.1/wgpu/enum.SurfaceColorSpace.html).
A backend name is not evidence of display HDR support. `GpuCapabilities::supports_hdr`
is removed. Whether the display is in high range, and its headroom, come from the
`flui_platform::DisplayColor` the platform reports for the window's display; only without
one does it read wgpu's `DisplayHdrInfo` (ADR-0256 §2,
`the_platform_colour_decides_the_display_state_over_the_surface_report`). A high-range
display whose headroom is no more than white is SDR, and one reported in sRGB gets no
wide-gamut surface. A headroom or luminance the surface reports that is no finite number
is SDR white too, never a display that reports nothing
(`hdr_on_a_display_without_headroom_falls_to_wide_gamut_then_srgb`). A window slot keeps the
newest report apart from the one its surface was given (`WindowSlot::set_display_color`):
when they differ the held surface is configured again, and every later configuration (a
restore, a device rebuild) resolves the newest, never the report captured at attach; the
executor hands the slot each kind's latest value once a turn
(`a_windows_colour_and_latency_reach_the_backend_once_a_turn`).
There is no arbitrary format fallback: incompatible capabilities produce
`UnsupportedSurfaceColorConfiguration` before a configuration commits.
The error is nonretryable; the slot keeps its previous configuration, or none after a restore.

Selector tests cover format negotiation across `Srgb8`, `WideGamut` and `Hdr`,
both UNorm byte layouts, fallback when headroom is absent, and unsupported pairs.
GPU tests draw through the production painter and presentation transform shaders
to verify dark, midtone, colored, saturated, partial-alpha and HDR swatches.

Where this crate's shape is a deliberate choice rather than the obvious
transcription. Protocol-level contracts point at their ADR; the rest are
local. Each names the test that pins it.

### 1. wgpu is the engine; the crate is flat

No `wgpu` module, no `wgpu-backend` feature. `flui_engine::wgpu` names the
linked wgpu crate so an embedder that hands over a device or reads a surface
format names the same version without a second dependency line (the
`egui-wgpu` / `iced_wgpu` convention). `RasterBackend` is the raster
executor's seam: `GpuContext` implements it, and the testing kit's
`ScriptedSlots` drives the executor and flui-app's raster host without a GPU.
Its `Box<dyn RasterBackend>` impl lets the host pick the stand-in in tests
without making the executor generic up the stack. A trait or
feature whose only justification is a backend swap is deleted, not kept
warm.

### 2. One concrete recorder, an exhaustive match per layer on enter and exit

`LayerDispatcher` is the one recorder between the layer walk and the painter: no trait object
and no generic stands between them. A layer's enter and exit are `LayerDispatcher::enter_layer`
and `exit_layer` (`layers/dispatcher/layer_scope.rs`), one exhaustive match each over `Layer`
with no `_` arm, so adding a variant is a compile error at both rather than a silently ignored
layer, and the guard of each push is read beside the guard of its pop. A `DrawCommand` reaches
its method through `routing::dispatch_command`, one exhaustive match over `DrawOp`. The one
`dyn` on the frame path is flui-app's `Box<dyn RasterBackend>`, called once per slot operation,
never per layer.

### 3. A window's surface owns its target — [ADR-0063](../../docs/adr/ADR-0063-the-renderer-owns-its-surface-target.md), [ADR-0305](../../docs/adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §2

`GpuContext::bootstrap` and `SurfaceFactory::create` take the window's
`Arc<dyn SurfaceTarget>`, owned and `'static`; the surface is created over it
(held as the crate-private `WindowTarget` bound) and `SurfaceLease`
guarantees the surface drops before the target it borrows. The lease also
keeps who paces the surface, `SurfaceTarget::frame_pacing` read once when it
is made, which picks the present mode at every configuration
(`surface::pacing::present_mode`, ADR-0356): `Fifo` for a surface its display
paces, `Mailbox` or else `Immediate` for one its compositor paces (Wayland).
The compile-fail fixture `surface_factory_rejects_borrowed_window` pins that
a borrow cannot be handed in; `surface/lease.rs`'s
`drop_order_is_surface_before_target` pins the drop order.

### 4. Clip coverage mixes the complete operator result with the destination

Coverage is independent of source alpha. Destination-destructive operators
must mix the fully evaluated operator result with the prior destination using
the final clip coverage; transparent source texels inside the group region
remain meaningful. The portable destination-read composite path provides this
mix without requiring dual-source blending. Capability-specific dual-source
shape pipelines remain an optimization, not the contract for group coverage.
Direct Tess/Gradient draws use independent unblended paint and coverage planes
when their accepted result cannot use fixed-function blending and dual-source
blending is unavailable. Fractional Plus always uses the portable path: clamp
the full operation before mixing coverage. Scratch textures are cropped to
conservative geometry bounds and the recorded scissor. An immutable crop mapping
preserves world coordinates and restores attachment coordinates for mask loads.
Crop origins preserve the attachment's 2×2 derivative grid; the original scissor
still bounds isolation and composite writes. Invisible SSAA paths are no-ops
before backdrop admission.
Each logical primitive composites before the next overlapping operation.
SSAA Plus resolves a separate geometry plane with the same downsample mapping.
[ADR-0103](../../docs/adr/ADR-0103-portable-independent-primitive-coverage.md)
replaces the former direct-draw capability decision.
Every routing predicate here (`destination_alpha_scale_for`,
`coverage_must_not_fold`, `is_tile_safe_for_ssaa` and the portable-path checks)
is an exhaustive match on `BlendMode::coverage_class` from `flui-painting`, the one
classification of the modes, so a new mode is classified once and every path
follows it. `coverage_class_names_the_destination_factor_blend_state_for_uses`
ties each class to the destination factor `blend_state_for` gives it and to
`Color::blend`.
`coverage_blend_reads_back_as_specified` checks the portable result, including
transparent Clear, gradient alpha and intrinsic edges, crop ordering and saturated
SSAA Plus. `FramePainter::render_to_texture` creates its own base-mip view from a
validated backing texture. `featureless_direct_aa_refusal_recovers` retains the
view-only refusal and next-frame contract; `limited_mrt_coverage_refusal_recovers`
and `invalid_texture_target_recovers` pin requested limits and target admission.
`grouped_clip_prefix_and_destructive_coverage` asserts Clear, Src and DstIn
on a fractional clip edge. Native readbacks pin the contract; browser and mobile
runtime execution remain separate evidence from native runs and cross-typechecks.

### 5. A gradient's blend mode is pipeline state, keyed per draw run

`GradientPipelines` caches one pipeline per `(GradientKind, BlendMode)` and a
gradient run (`record::command_ir::GradientRun`) carries the mode beside the scissor,
so a run ends when either changes. Before this the three gradient pipelines
were built with a hard-coded `ALPHA_BLENDING`, and every non-advanced mode a
caller set was accepted and discarded. Consequence: the gradient fragment
emits premultiplied colour and `SrcOver` moved to
`PREMULTIPLIED_ALPHA_BLENDING`, which is not byte-identical to the old
straight-alpha path (below one part in 255; the readback tolerances absorb
it). Admission accepts at most `MAX_GRADIENT_STOPS` stops per draw; excess stops produce
`PreparedResourceLimit` instead of truncation, as described in bounded gradient work.

### 6. Path clips use bounded geometric membership

Path commands lower through Lyon's mature path representation and curve
flattening into a bounded edge tape. The GPU evaluates the admitted fill rule;
the transformed bounding box only limits work and does not replace membership.
An empty intersection path clips everything. The historical test name
`a_path_clip_lets_through_what_lies_inside_the_box_but_outside_the_shape` is
preserved for existing references, but its assertion now requires the triangle
exterior to retain the backdrop; it no longer promises bounding-box leakage.
`an_empty_clip_path_clips_everything` retains the empty-input contract.

### 7. Superellipse clips use analytic sample membership

The mask shader evaluates the n=4 superellipse at the common membership samples,
with independent elliptical corner radii. This is analytic Boolean membership,
not the old single SDF slot and not tessellation of the rounded clip itself.
`the_squircle_sdf_agrees_with_the_cpu_path_across_the_whole_boundary` keeps its
historical name and independent geometric oracle. New elliptical and nested
witnesses are in `nested_exact_clip_geometry_and_coverage`.

### 8. Difference is the exact complement within the inherited clip

Clip expressions preserve ordered Intersect and Difference operations. A
Difference subtracts its shape from the inherited membership; it is neither
ignored nor installed as Intersect. The historically named
`every_canvas_clip_shape_refuses_difference_rather_than_inverting` now asserts
both retained exterior and removed interior for rect, rrect, superellipse and
path. Invalid geometry returns a typed error instead of silently installing a
different operation.

### 9. Clip offscreens and nested image filters preserve ordered content

`Clip::AntiAliasWithSaveLayer` opens an offscreen bounded by the clip's own
scissor, including inside image filters. Coverage applies once to the finished
group. Rect AA also resolves geometric membership; a hard rectangular scissor remains a work bound.

`FilterOp` retains every ordered draw item plus the final segment. Source support,
backwards required input, evolving intermediate support and the final composite
clip have separate roles. Each Blur axis uses the shader's
`ceil(sigma * 1.7320508)` support; Morph uses `ceil(radius)`. The finite input
working domain is bounded by desired output plus accumulated per-axis support,
including enclosing filters' input demand. Distant scene geometry cannot enlarge
it. Antialiased primitive bounds include the shader's fringe before pixel cover.

Flat and nested input share a signed root-to-attachment mapping. Immutable
viewport bindings carry the attachment origin; primitive geometry, gradient
coordinates and analytic clips remain in root space. Scissors clamp only after
mapping to their actual attachment, and membership masks compose the same origin
into their attachment-to-root mapping. The two whole-pixel spaces are types
(`pixel_space.rs`): a recorded scissor is a `RootRect`, an attachment's place in
root space is an `AttachmentOrigin`, and a pass takes its scissor as a
`TexelRect` (`CountedPass::set_scissor`), which `RootRect::in_attachment` alone
derives from a recorded one and which always holds a texel: its fields are
private to that module. An integer texel grid keeps the final
composite aligned while cropping it independently of the input working domain.
Replay restores the previous attachment state on both success and refusal.
The frame boundary resets it after a contained unwind.

Dimensions, cumulative sampling work and prepared resource charges are admitted
before foreground texture acquisition. Existing submission/completion ownership
retains these charges; this is not a budget for every resident GPU allocation.
Nonfinite/negative radii and sigma that cannot preserve valid shader arithmetic
produce a typed geometry error. Zero sigma on either axis is identity on that
axis and preserves the source's antialias coverage.

`foreground_filter_viewport_crop_contract` compares direct replay and recorded
scenes with the corresponding crop of a larger rendering. The independent
`foreground_filter_chains_match_independent_nested_layers` compares Compose with
separately nested filters, preventing both crop renders from sharing an
intermediate-support defect. `image_filters_keep_nested_opacity_and_both_siblings`
and `a_clip_inside_an_image_filter_layer_keeps_its_content_and_its_siblings`
retain the earlier ordering and group-coverage witnesses.
`foreground_filter_invalid_parameters_refuse_and_recover` and
`foreground_filter_prepared_quota_refusal_keeps_next_frame_deliverable` pin
parameter admission and the next healthy frame after resource refusal.

### 10. Group and backdrop composites preserve their recorded operator

Save layers and ordered backdrop items composite through the shared group-texture
path, with their recorded blend mode and captured clip expression. Shader masks
apply the requested operator between shader source and child destination inside
their isolated group; the finished result composites SrcOver into its parent
(ADR-0099 §4). A Clear mask therefore makes its group transparent while preserving
the parent backdrop. `layer_effects_capture_as_specified` pins source/child order,
transparent masks, empty-child Src and trailing siblings.

### 11. Shader masks reuse the containing painter and replay resources

A mask records its children and terminal shader into the existing painter's
ordered IR. It does not create another painter, glyph atlas, pipeline set or
submission owner. Explicit isolation prevents ordinary opaque-layer reintegration
from applying the mask operator directly to the parent. Nested groups use the
same replay executor and DeviceDomain; effect nesting is admitted before replay.
### 12. A zero-sized resize mints nothing

A `SlotChange::Size` with a side of zero or less answers
`SendOutcome::Unconfigured` instead of a fresh `SurfaceGeneration` that every
subsequent frame would be rejected against; the caller (`flui-app`'s raster
lane) keeps its last generation. A window
minimised to zero is a pause, not a new surface epoch.

### 13. Frame failure does not leak painter state

The swapchain frame's content step (`FrameSteps::content`) returns
`Result`; on the error path the painter's
end-of-frame maintenance still runs before the error propagates, so the next
frame starts from balanced stacks rather than the failed frame's leftovers.
The raster executor does the same for a slot's frame: a panic inside the
backend is contained, settles the frame as `FrameStatus::Retry` and leaves
the slot owing a full repaint.

### 14. `GpuServices` and `RasterOptions`: deleted, not carried

Two public types whose every reader was their own test. `GpuServices`
(ADR-0045 decision 2) shipped only its offscreen half while the working
windowed entry point was hidden; `RasterOptions` (decision 6) was a DTO
the former raster owner stored and never read, advertising a range the capacity-one
mailbox could not reach. Both ADR decisions carry an implementation-status
paragraph; the pacing surface returns with a real consumer.

### 15. One gradient path: a shader on a fill paint

The command methods `render_gradient`/`render_gradient_rrect` and the painter's
`draw_gradient_rect` / `draw_radial_gradient_rect` / `draw_sweep_gradient_rect`
/ `draw_shadow_rect` are deleted with the display-list variants they served
([ADR-0066](../../docs/adr/ADR-0066-display-list-command-representation.md)).
A gradient arrives as `Paint::shader` on `Rect`/`RRect`/`Circle` (or on a
path, below) and reaches `DrawBatcher::dispatch_shader`, which is the only
lowering: it carries
the paint's blend mode (decision 5), its `anti_alias`, the painter's
transform, and the rounded rect's real `[tl, tr, br, bl]`. The deleted path
had none of those — it collapsed the corners to one radius and handed the
batcher untransformed bounds — so this is a fix as much as a deletion;
`gradient_rrect_keeps_per_corner_radii` is red against a uniform radius.
`GradientStop` and `ShadowParams` are crate-private batch payloads now, with
no root re-export.

A shader on `draw_path` takes the same lowering over a mesh. The path's
tessellated outline (fill, stroke or dashed stroke, from the shared path
cache) enters the segment's gradient mesh arena in the instance's unit-square
coordinates, and its run (`GradientRun::mesh`) draws that one instance over
those triangles instead of the unit quad. The vertex stage, transform, analytic
clip, stop table, blend-mode pipelines, portable coverage and advanced
isolation are the rounded box's, unchanged; bit 31 of the stop-count word
switches off the box's own SDF edge, because the triangles are the coverage.
The outline is aliased like the solid tessellated route outside SSAA, and
`Shader::Image` still declines to the solid route. Before this the path route
had no shader branch and painted `Paint::color`. The `path_*` rows of
`gradients_read_back_as_specified` read linear, radial and sweep ramps on a
filled triangle and a stroked arc, under mirroring and rotation, scissor,
rounded and path clips, `Multiply` and `Plus`, and between quad gradients.

Every closed-form shape the rounded box cannot express takes the same mesh:
stroked rects, rounded rects and circles, filled and stroked ovals and arcs
(whose instanced `SrcOver` fills carry no shader), `draw_drrect` rings and
`draw_line`. Each tessellates its fill or stroke in local space and hands it to
`DrawBatcher::draw_shaded_tessellation` before any solid route is chosen. A
filled rect, rounded rect or circle stays on the anti-aliased rounded box. The
`shape_*` rows of `gradients_read_back_as_specified` read each of these on the
GPU.

### 16. Text is a glyph batch of the segment; the engine owns the atlas

glyphon is gone ([ADR-0067](../../docs/adr/ADR-0067-engine-owned-glyph-atlas.md)).
A paragraph arrives as the `ShapedParagraph` its recorder measured
(ADR-0416 §4) and is recorded by `DrawBatcher::draw_paragraph`: each run's
face goes into the atlas rasterizer's registry (`FontRegistry::prepare_run`;
a run whose blob holds no face is warned and skipped), each glyph the run
places (`ShapedRun::placed_glyphs`, a `GlyphKey` per glyph) is looked up in
the atlas, rasterised on first use through `FontRasterizer`, and pushed as a
`GlyphInstance` into
`DrawSegment::glyph_batch` under the same scissor run, immutable clip expression, and layer
opacity every other instance gets. `DrawRun::Glyph` preserves its recorded
position among the other primitive families; adjacent compatible runs may share
a render pass, without moving a glyph across an intervening draw.
What that deleted: the per-segment glyph ranges (`text_start..text_end`),
the "claimed text" bookkeeping and the trailing gap passes that drew text
captured by a filter or advanced shape over everything, `seal_text_tail`,
one render pass per text-bearing segment, and the sRGB→linear colour
conversion glyphon applied to text on a gamma-space target
(`glyph_colour_lands_as_recorded`).

Each run takes one of two routes
([ADR-0430](../../docs/adr/ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md),
`record/batches/text/route.rs`). Under a `Ctm` whose grid is `Direct` (at rest,
or moving only by translations it carries in whole pixels, ADR-0425 §3) with
equal scales on both axes, a run of at most `MASK_MAX_DEVICE_SIZE` (64) device
pixels per em is hinted masks on the grid, placed from the `PixelFrame`'s whole
pixels and fraction. Every other run, a moving scale or rotation, a rotated,
skewed or non-uniform transform, a projection or a larger size, is the glyphs'
canonical MSDF slots at `MSDF_CANONICAL_SIZE`, each quad carrying the CTM's
linear part over the canonical scale: a zoom or a spin asks the atlas for the
same keys on every frame
(`a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place`,
`each_run_takes_the_route_its_transform_and_size_give_it`). A field glyph whose
mapped quad, rounded out to device pixels, misses the scissor records no
instance, as a grid glyph does not
(`a_field_glyph_outside_the_scissor_records_no_instance`).
The engine names no shaper and depends on none: no cosmic-text, Parley,
fontique, skrifa, zeno or swash type or crate, and no text context, font collection
or paragraph spec either (`the_engine_does_not_shape`). `etagere` stays
behind `resources/glyph_atlas.rs` the way `lyon` stays behind `record/tessellator.rs`.

A text shadow (`DrawOp::ParagraphShadow`, ADR-0309 §3) goes through the same
batcher with `GlyphInk::Silhouette`: every glyph is filled with the shadow's
colour, and a colour glyph's page is read as coverage (atlas lane `2` in
`glyph_instanced.wgsl`), so an emoji casts a silhouette. A blurred shadow opens
an image-filter layer around its glyphs within
`FramePainter::draw_paragraph_shadow`. The layer is the glyph quads' box grown by
the kernel, since glyphs count in a filter's source bounds like every other
bounded primitive. The sigma is converted to device pixels with the transform's
largest scale and clamped to `MAX_TEXT_SHADOW_DEVICE_SIGMA` (64), which keeps a
shadow's full-resolution sampling within the frame's effect budget until a
downsampled blur lifts it. A sigma whose square is not a normal `f32` draws the
shadow sharp. A style value never becomes a recording error
(`text_shadows_read_back`).

`GlyphAtlas<R: GlyphRasterizer>` is generic over where bitmaps come from: it
hashes `R::Key` and owns `R`, taking it by `&mut` on a miss and on a grow. The
painter's is a `TextAtlas`, `GlyphAtlas<FontRasterizer>`: the rasterizer owns
the registry of every face a paragraph drawn through it named, so a key stays
valid while the atlas lives, and rasterization takes no lock and shares no
font state with any UI runtime. A window slot's lent render (`RasterExecutor::render_immediate`) selects a plugin
font source; the first scene from a hook and every successful image reload
request a reset. Switching ordinary ↔ plugin sources also replaces the complete
`TextAtlas` between frames, including its registry and bitmap entries. Blob ids
are local to the image that created them, so retaining either cache across an
image transition could draw a previous image's face under the same glyph key.
Ordinary managed `render_frame` selects the ordinary source too. The shared
`FrameProtocol` selector forces full repaint before damage planning; an unchanged
producer diff cannot leave pixels from the previous namespace on screen.
Previously submitted GPU work owns its resources, so replacing the atlas does
not require waiting for the device.

`ordinary_to_plugin_repaints_with_the_new_font`,
`a_reloaded_plugin_repaints_with_the_new_font` and
`plugin_to_ordinary_repaints_with_the_new_font` in `parley_runs_read_back`
read back two distinct fonts sharing a glyph key, against independent fresh
captures. Each transition starts with `NoDamage`. The private retained capture
uses the production source selector and frame protocol; painting's
`testing::paragraph_with_font_ids` models image-local counters restarting, which
cannot be injected through the production paragraph constructors. Plugin atlases
use `FontRasterizer::with_owned_fonts` to copy a newly admitted font into
host-owned bytes (painting's decision 18); ordinary atlases retain shared sources
to preserve their weak source-cache identity. Switching sources
also allocates a fresh atlas, while frames within one source retain it.
Recovery and a surface-format change also replace the painter. Their shared
format-consumer factory constructs its empty atlas using the current
`FrameProtocol` source: a warm plugin frame can then omit a reset without
retaining image-dependent font storage. The new atlas starts an empty font
namespace; ordinary replacements continue to retain shared sources.
`plugin_fonts_survive_format_replacement`,
`plugin_fonts_survive_domain_replacement` and
`ordinary_fonts_retain_sources_after_replacement` in
`painter_images_and_offscreen_results_read_back_as_specified` exercise the
actual factory and atlas with source retirement probes, uncached glyph bitmap
comparison and atlas upload. This private seam is needed because native surface
replacement requires a live window; it does not claim a native recovery run.

Bitmap bearings and dimensions are widened to `i64` before forming a glyph quad
and testing the scissor. An admitted `i32` origin can have ink outside that range;
clipping must not first overflow the bitmap offset. The public painter calls in
`extreme_glyph_bearings_do_not_overflow_before_clipping` draw real glyph bearings
at both lower coordinate endpoints and compare subsequent visible ink with a
reference readback. This preserves integer placement through clipping, without
promising extreme-coordinate GPU floating-point precision.


`parley_runs_read_back` reads back what paint now
draws: hard breaks, synthetic bold, host fallback faces, right alignment and
the device baseline. `GlyphImage` validates CPU byte storage at construction
(ADR-0122); the atlas does not repeat that invariant. A valid bitmap can still
exceed the device's texture limit, so allocation refuses it before eviction or
page growth and converts dimensions to the packer's signed representation with
checked conversions. A grow re-uploads a re-rasterized glyph only if it has the
size and content kind its slot was given. A glyph that fails the grow
check is dropped from the cache, as after a `None`, so its next use asks
again; its allocation is freed at the end of the frame if the frame already
drew from it, so no other glyph is packed into a region a recorded draw
samples. `rasterized_glyphs_land_and_equal_keys_share_a_slot` pins the placement
path a real rasterizer takes.
`failed_glyph_replay_retries_without_reusing_recorded_regions` models a missing
bitmap, valid bitmaps with changed size or content, and competing failures on independent keys through the private
rasterizer seam. Failed replay removes the cache entry even when the rasterizer
returns `None`; the replacement texture contains no uploaded bitmap for that key.
The next use retries, healthy keys remain cached, and retry allocations cannot
reuse regions already referenced by the current frame. This checks recovery and
allocation ownership, without claiming that a failed bitmap can still be drawn
in the frame which first requested it.
The same family produces a valid CPU bitmap beyond a deliberately small device
limit, proves refusal without replaying healthy glyphs or growing the page, and
then admits a valid bitmap for the same key. Width and height are separate rows.
CPU byte-count overflow and malformed storage are painting constructor tests.

### 17. One rounding rule per purpose: content edges fit, bounds cover ([ADR-0425 §1, §3, §4](../../docs/adr/ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md))

`GpuStateStack` holds one `Ctm` (`src/record/ctm.rs`): the matrix a draw is
mapped by and the grid content edges fit in, whose fields only `Ctm::concat`
writes, so the matrix never moves apart from its grid. The grid is `Direct`
while the rest frame, the composed transform with every moving matrix left
out, is a translation plus a positive axis-aligned scale, and `Off` once a
matrix at rest rotates, skews, reflects or projects. A moving translation
keeps the rest frame and is carried in whole device pixels, which the drawing
matrix takes in place of its fraction; a moving matrix that is not a
translation makes the grid `Off` until `Grid::Carried` is built. A command's
transform, installed outside the save stack, keeps and reinstalls the whole
`Ctm` it replaced.

Which rule turns a device float into a whole pixel is decided by what the
rectangle is for:

- **A content edge fits** through `GpuStateStack::fit_edges`, the one function
  every axis-aligned pipeline takes its rectangle through: on a `Direct` grid
  a local `x` lands on `whole + fit(scale × x + fraction)`, nearest boundary
  with ties toward +∞ and a coordinate within `TIE_REACH` (1/512) below a half
  counted as the half, so two expressions of one edge land on one boundary. It
  yields a `Fitted`, which only it, `fit_ring` and `fit_hairline` construct
  and which the carriers that bake a rectangle parallel to the axes take
  (`RectInstance::rect`, `RectInstance::rounded_rect_corners`, the four-vertex
  route of a blended rectangle). A carrier that draws between pixels takes the
  `NotSnapped` that sent the draw there: off the grid, an axis thinner than a
  device pixel, or a shape with no edge parallel to an axis. An axis counts as
  thin when it is short of one device pixel by more than `THIN_SLACK` (2⁻²⁰): a
  band authored at a resolved width (ADR-0425 §5) and placed by its far edge
  (`y1 - w`) can come out a last bit under its pixel, and it fits; an axis that
  fits to under one pixel is thin too. One that serves
  both takes the `Result` (`ImageQuad::try_new`, `Tessellator::tessellate_drrect`).
  `Paint::anti_alias` selects the aliased flag only; a fitted edge has coverage
  0 or 1 either way.
- **A ring fits both edges** through `GpuStateStack::fit_ring`: the outer and
  inner rectangles' edges each fit as content, so a ring's inner edge is the
  edge of a box inset by its width; a side with a width whose two edges land
  on one boundary takes one device pixel inward. `fit_hairline` gives a
  hairline parallel to an axis the one device row or column that holds its
  centre line.
- **A clip is one rectangle.** A rectangle clip's scissor is its fitted device
  rectangle and its clip link holds `Fitted::local`, so the mask and the
  scissor cut at one edge; an anti-aliased rectangle clip on the grid is a
  scissor too. A rounded or superellipse clip fits its bounds and keeps its
  radii. Off the grid a hard clip covers its device bounding box.
- **Bounds cover** through `GpuStateStack::fit_cover`, the `f64` bounding box
  of the corners under the drawing matrix, floor of the minimum and ceiling of
  the maximum: the scissor in front of a rounded or squircle clip's SDF, a
  path clip's bounding box. A site with a device rectangle and no stack keeps
  `geometry::cover`: the damage scissor, backdrop-filter and advanced-blend
  copy regions, filter offscreens and SSAA tiles. None of them may lose a
  partly covered pixel: behind an SDF that pixel carries the feathered fringe
  (`modes_that_cannot_absorb_coverage_feather_their_partially_covered_edge`
  samples it).

| Pipeline | On the grid | Between pixels |
|---|---|---|
| Rectangle fill, its blended four-vertex route | `fit_edges` | off `Direct`, thinner than a pixel |
| Rounded rectangle and superellipse fill | `fit_edges` on the bounds; radii as recorded, clamped to the fitted size | the corner curves |
| Gradient and image-shader fill of a rectangle or rounded rectangle | `fit_edges` on the box; the shader's points stay where they were recorded | a mesh, a fragment program's box |
| Image, image region, texture | `fit_edges` on the destination; the source maps onto the fitted quad | an atlas sprite |
| Repeated image, nine-slice | `fit_edges` on each tile or slice, so two share the edge between them | a tile or slice thinner than a pixel |
| Ring (`DrawOp::DRRect`) and stroke of a rectangle | `fit_ring` on the bounds of the two shapes, a stroke's ink drawn as a ring | the corner curves; a dash, a bevel, a stroke at least as wide as its rectangle |
| Line parallel to an axis with a width and butt or square caps | its ink through `fit_edges`, a rectangle instance | an oblique line, round caps |
| Hairline parallel to an axis with butt or square caps | `fit_hairline`, a rectangle instance | an oblique line, round caps |
| Hard and anti-aliased rectangle clip | `fit_edges` for the scissor and the link | off `Direct`: the bounding box is covered, the link as recorded |
| Rounded and superellipse clip | `fit_edges` on the bounds, `fit_cover` for the scissor | the corner curves |
| Path clip bounds | `fit_cover` | the path |

The other pipelines of ADR-0425 §4 (inset shadows, a shadow's bounds, a
layer's and a backdrop's bounds clip, a fragment program's fill and a
paragraph's top) still draw at their fractional device positions: see Open
items. A
recording keys a chunk by the grid's variant and, under `Direct`, by the rest
frame's scale and fraction (`RasterKey::from_ctm`), so a carried translation
changes no bit of the key and replays through the whole-pixel splice.
Locked by `a_grid_follows_the_rest_frame`, `two_expressions_of_one_edge_fit_alike`
(`src/record/ctm.rs`), `every_axis_aligned_pipeline_lands_on_pixel_edges`,
`a_moving_translation_keeps_every_device_size` and
`a_ring_and_an_inset_box_share_their_edge` (`src/record/batches/pixel_edges.rs`),
`a_hard_rect_clip_keeps_the_pixels_whose_centres_are_inside`
(`src/record/state_stack.rs`), and the readbacks of
`src/tests/grid_seam_readback.rs`, which draw each fitted pipeline beside a
fitted fill at a fractional offset.

### 18. Partial frames render into a retained target and blit — [ADR-0087 §4](../../docs/adr/ADR-0087-raster-contract-and-cpu-backend.md)

Damage arrives as `flui_layer::DamageRegion` on each `SceneSnapshot`: the
footprint of the scene patches since the version on screen, which the host holds
to that base with `RasterBase` (ADR-0304 §7). The enum is exhaustive (ADR-0304 §5): `Unchanged`,
`Region` of up to eight disjoint rects, or `Full` with its `FullReason`, and the
engine matches all three with no wildcard, so a new variant fails to compile
here. The tracker keeps the region's rects (a further one merges the cheapest
pair, as `Region` does), and a partial frame redraws them rect by rect or
under their bounding box (ADR-0304 §9), counted as `region_passes`: each
pass clears its own rect under its own scissor and walks the scene culled
by that rect. `frame/region_cost.rs` picks the shape each time the damage is
closed, at most `Region::MAX` rounds a frame, from a walk of the version
culled by the box: per rect costs each reached
chunk's commands times the rects it meets, plus `PIXEL_COST` a pixel and
`PASS_COST` a pass; the box costs each chunk's commands once, its own area
and one pass. The walk is skipped when the box's extra pixels, less the
rects' extra passes, outweigh `(rects − 1)` times the version's commands,
which the frame protocol sums once per version over every chunk the
version holds, with no cull; an effect costs only through the commands under it.
Rects in opposite corners of a grid of small chunks stay
apart (on the `raster_share` bench the box redraws nearly the whole
surface); a few rects over one large chunk take the box, which replays it
once (`a_region_is_redrawn_the_way_predicted_cheaper`,
`a_heavy_chunk_redraws_a_region_under_its_bounding_box`). A box is closed
again before it is drawn, so a reader it meets is redrawn whole. A chunk that meets two
rects is drawn in each pass, from its kept recording when it has one, and
recorded again in each pass otherwise ([gaps](../../docs/gaps.md)). No
pixel outside the rects is written and every chunk that meets a written
pixel is drawn there once, in paint order
(`region_frames_match_a_full_frame`); one scissor around the region with the
walk culled per rect would clear the gap without redrawing it and blend what
meets both rects twice. The damage is closed over backdrop readers rect by
rect (`FrameProtocol::include_backdrop_dependencies`): the closure of a
region leaves each read footprint it joined inside one rect, and a reader
in the gap between kept rects, which no rect meets, is left as the last
frame drew it
(`a_backdrop_reader_in_the_gap_between_a_regions_rects_is_left_alone`,
`a_backdrop_effect_in_the_gap_between_a_regions_rects_is_left_alone`). Damage
that meets one member of a backdrop group takes the rect over every member,
so the group lies in one rect, and the one pass that redraws it captures at
the first member that writes, as a full frame does
(`a_backdrop_group_takes_one_rect_of_a_region_frame`,
`a_backdrop_group_outside_the_damage_still_captures_at_its_first_member`,
ADR-0230). Snapshots stay keyed by pass, so no pass reads a capture another
pass took before it cleared its rect. The raster executor hands each frame's region to the
slot's backend. Every draw it asks for (a frame, a tick of a tracked scene, a lent scene) goes
through `executor/draw.rs`, which contains the call, leaves the slot owing a full repaint unless
the draw was shown, and counts a draw that panicked as a painter reset; a frame rejected on a
stale generation or hidden owes one too, a superseded frame's region is folded into the frame
that replaced it, and the debt is forgotten only once a frame or a tick is presented.

wgpu does not expose a swapchain image's age, so pixels outside a scissor on
a freshly acquired image come from an arbitrary older frame. A partial frame
therefore never renders into the swapchain: `damage::plan_frame` sends it
into `RetainedTarget`, a surface-format texture holding the last frame, which
is blitted whole onto the swapchain. A full frame renders directly and
leaves the target invalid; the first partial frame after it renders in full
into the target (the warm-up), and only later ones are scissored. On a
surface without `COPY_SRC` every frame goes through the target, which
replaces the pooled intermediate that path used to take. The target is
allocated by the first frame that needs it. A replacement uses a distinct
candidate ([ADR-0100](../../docs/adr/ADR-0100-prepared-gpu-work-and-retained-frame-commit.md));
a partial candidate first copies the committed pixels, then repaints the damage.
Only a successful submission sequence promotes it. A failed candidate preserves
the previous committed pixels and forces a full retry. Two BGRA8 targets require
16.6 MB at 1920×1080, excluding driver overhead. Resize, reconfigure and surface
recreation invalidate the retained content; `release_surface` and device recovery
drop the targets. Submitted uses keep their resource charges until completion.
No named Flutter test is replaced by this wgpu-specific ownership decision:
swapchain buffer-age assertions do not apply to this API. FLUI's
`tests::damage_readback::an_invalid_target_promotes_to_full`, including its
`bounded_reused_targets_preserve_pixels` row, pins failed-candidate preservation,
two-slot reuse and resize recovery.

Each pass of a partial frame clears its rect with an opaque fill inside its scissor
(`damage::begin_partial`) before the content, not with the full clear pass,
which would wipe the retained pixels. A shape that reads the destination across
a pass's rect is redrawn whole, because the damage is closed over its chunk
(ADR-0304 §6, `a_destination_reading_shape_across_a_region_pass_is_redrawn_whole`),
so no pass draws it cut by a scissor and no next frame owes a repaint for
it. The full clear and the
partial clear paint one constant, `frame::protocol::BACKGROUND`.

Every window, the web's canvas included, draws through a slot of the raster
executor (`RasterBackend`), whose frames apply the damage the retained scene
publishes. `RasterExecutor::render_immediate` is the entry point for a frame no
producer accounted for (a hot-reload plugin's scene): it renders in full,
invalidates the target and makes the next frame full, because the owner plans
damage against the version the raster side acknowledged (`RasterBase`), which
a scene rendered here never advances, and a partial frame would otherwise
scissor over pixels the owner never saw.

FLUI has no per-buffer damage accumulation (buffer age), so it keeps a committed
retained image and prepares a candidate; it rounds damage outward with a 1 px anti-aliasing
margin (`DamageRect::try_covering`) rather than aligning to tiles; and a frame with
nothing damaged does not present (`PresentOutcome::NoDamage`).

Before candidate isolation, `render_throughput`'s `damage_retained_target` group (1920×1080,
translucent full-surface layers, 128 px damage, one desktop adapter): full
direct 343 µs / 1.07 ms / 3.39 ms at 4 / 16 / 64 layers against partial plus
blit 340 µs / 262 µs / 301 µs; the blit alone 144 µs. The blit's bandwidth on
tile-based mobile GPUs is not measured. Those figures exclude candidate allocation
and copy; see the [measurement record](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/engine-foundation-measurements.ru.md)
for the current comparison and its limits. Locked by `src/tests/damage_readback.rs`
(through the crate-private `RetainedCapture`, which runs the renderer's own
`FrameProtocol` and `record_frame_content`; only the clear, the content
submission and the blit are its own), `damage::tests::plan_frame_table` and
the raster executor test `latest_frame_wins_and_superseded_damage_folds_into_the_survivor`. The windowed path itself runs only on a
developer machine: CI has no surface.

### 19. A layer composites its whole region with its recorded mode

A save layer and an opacity layer composite their whole region with the
blend mode they record ([ADR-0099](../../docs/adr/ADR-0099-save-layer-region-and-blend.md)
states the cross-crate contract). The region is the layer's bounds
mapped through the transform current at `save_layer`, cut by the clip in
force there (ancestor clip rects, a rounded clip, and a partial frame's
damage scissor); an unbounded layer's region is the clip itself. The
pixels the content left transparent are part of the layer, so a mode whose
`keeps_destination_under_transparent_source()` is false (`Clear`, `Src`,
`SrcIn`, `DstIn`, `SrcOut`, `DstAtop`, `Modulate`) changes every pixel of the
region, and an empty layer in such a mode still composites. The modes that
keep the destination (`SrcOver`, `DstOver`, `Xor`, `Plus`, the advanced ones)
look the same outside the content either way, but are now honoured as
recorded rather than collapsed to `SrcOver`.

Why this and not "replace only under the content":

- `save_layer(bounds, Src)` reads as "this region becomes exactly the layer".
  Replacing only under the content would make `Src` depend on how far the
  content happens to reach, and make an empty `Clear` layer do nothing.
- It is what a paint-level mode already does: a `Src` rect with a partly
  transparent shader replaces every pixel of the rect. Restoring a layer is
  a draw of its buffer over its region.
- The region is the bounds the author wrote, in their own space, moved by
  the same transform as the content, so it lands where the content does.
  Bounds left unmapped composited a translated or scaled translucent layer
  over the wrong rectangle and lost its content outside it.
- Clips still clip: a layer never changes a pixel its clip excludes, the one
  limit the author cannot reach from inside the layer.
- It is the extent the damage producer already reports (`DrawOp`'s damage
  extent for a bounded save layer is its mapped bounds; the scene footprint
  takes an opacity layer in such a mode as reaching everywhere), so a partial
  frame repaints
  everything the composite changes.

Edge cases:

- The region bounds the content as well as the mode: a composited layer
  shows nothing it holds outside its region, whatever its mode. Under a
  transform that keeps axes aligned (translation, scale, flips, quarter
  turns) the region is exactly the mapped rectangle, which is the composite
  quad. Under a rotation or skew it is the exact quad: the composite runs
  over its bounding box with the local bounds as a hard clip, for every mode,
  so content reaching past the bounds never shows in the bounding box's
  corners. The clip also routes an opaque `SrcOver` layer through the
  composite instead of splicing its content into the parent, and the
  advanced-blend composite carries it as a hard rectangle in the bounds'
  local space. Ambient and transformed bounds membership combine in the
  immutable composite expression instead of competing for one clip slot.
  Captured transforms are validated affine geometry: a transform with depth
  terms is flattened to its plane, and one with a perspective row draws its
  subtree through a projective image-filter group (ADR-0437), before either is
  captured.
  The conservative bounding extent still bounds damage.
- Composite quads are not anti-aliased: a pixel is in the region when its
  centre is. Damage rounds outward by a pixel (`DamageRect::try_covering`), so
  every changed pixel stays covered.
- The composite pipelines of the destination-replacing modes write
  transparent texels instead of discarding them (`replaces_destination` in
  `texture_instanced.wgsl`); only a fragment the clip excludes is dropped.
- A shader mask's and a backdrop filter's offscreen is drawn outside the
  ancestor clips, so their composite carries the scissor and complete inherited expression
  in force when they were queued, whatever their mode, at the top level and
  inside an opacity layer's offscreen alike.
- A shader mask is not such a layer. Its mode combines its shader with its
  child, which the mask pass does, and its result composites `SrcOver`:
  applied again at the composite, the default `Modulate` (or the gradient-text
  `SrcIn`) would multiply the child by the backdrop and erase the backdrop
  around it. The requested operator runs inside the isolated child group.

Locked by `tests::layer_blend::gpu_tests::a_layer_composites_its_whole_region_with_its_mode`
(mapped, scaled and rotated bounds, an empty `Clear` layer, rect and rounded
clips, a translucent translated layer, rotated translucent, opaque and
`Multiply` layers whose content overruns their bounds, an opaque `DstOver`
layer),
`tests::damage_readback::an_effect_layer_composites_its_whole_region_with_its_mode`
(opacity layers, a clipped `Modulate` shader mask that keeps the backdrop
around its child, and a clipped mask inside an opacity layer), and the damage
rows `a_removed_translated_src_save_layer_leaves_nothing_behind` (a rotated
opaque layer among them, its full frame against its partial one),
`a_removed_destination_affecting_layer_leaves_nothing_behind` and
`a_change_beside_a_viewport_compositing_layer_matches_a_full_frame`.

---

## Open items

- **`catch_unwind` around `render_scene`.** A panic inside a layer's paint
  poisons the frame rather than isolating the layer; changing that is a
  contract change that needs its own ADR.
- **The remaining pipelines of ADR-0425 §4.** Inset shadows, a shadow's
  bounds, a layer's and a backdrop's bounds clip, a fragment program's fill
  (whose `uv` spans its box) and a paragraph's top still draw at their
  fractional device positions; each takes its rectangle through `fit_edges`
  or `fit_cover` and its carrier takes the `Fitted` or the `NotSnapped`, as
  decision 17's rows do. Of the tessellator's entries only
  `tessellate_drrect` and `tessellate_rect_stroke` take a placement or a
  `NotSnapped`. [docs/gaps.md](../../docs/gaps.md#accepted-adr-sections-not-built-yet)
  holds the bullet.

### 20. Immutable clip expressions resolve Boolean membership before coverage

Clip geometry captures the validated f64 affine transform at record time.
Singular Intersect is empty; singular Difference leaves prior membership intact.
Non-finite geometry, negative extents/radii, unsupported transforms and GPU
coordinates outside the admitted magnitude (2^20) return typed errors; values
are not silently clamped into another shape. `clip_failures_and_singular_membership_recover`
asserts refusal and the next valid capture.

A persistent expression lowers to portable fixed uniforms: at most 64 nodes and
512 edges. Boolean membership runs on a common 8x8 sample grid before one R8
coverage resolve. An entirely HardEdge expression checks the pixel center once,
with the work allowance charged for that single Boolean fold. Repeating a shape
is idempotent; multiplying already-resolved
R8 masks is not the expression algebra. Each encoded target gets frozen mapping,
mask and consumer uniforms. A scaled SSAA/offscreen attachment resamples geometry
in its attachment sample domain rather than resizing a root-resolution R8 mask.
A mask is read only by fragments that pass their draw's hardware scissor, so it
is resolved over the clip's root bounds mapped into the attachment, cut to the
footprint of the draws that read it: the bounding box of their scissors, clamped
to the attachment as replay clamps them (`MaskFootprint`, `mask_crop`). A partial
frame's damage and a clip's enclosing rectangle are such scissors, so neither
pays for pixels no draw writes; analytic shadows draw under their recorded
scissor like every other instanced kind. A footprint no draw reaches fails
closed to the empty mask, and a cached mask answers only crops it contains.
`a_partial_frame_resolves_clip_coverage_only_inside_its_damage` renders a
full-window clip whose whole-window mask is over the work ceiling, for every
kind of draw that reads a mask. Cumulative membership work is admitted across
the frame with a 1 billion unit ceiling. Both lowering CPU scratch and GPU
allocations enter existing admission/completion ownership.

SaveLayer separates inherited composite membership from membership introduced
inside its input. A prefix belongs to one group boundary and must not attenuate
both child pixels and their final composite. `grouped_clip_prefix_and_destructive_coverage`
pins the repeated-prefix case. `nested_exact_clip_geometry_and_coverage` pins
nested rounded geometry, repeated AA, independent rx/ry and fractional rects.
The native Windows GPU suite passes with `FLUI_REQUIRE_GPU=1` (59 tests, no
skips). This is execution evidence for this host, not every target/backend.

A layer that changes nothing where it composites (opacity 1, no tint,
`SrcOver`, no filter and no clip of its own, as `layers::compositor::composites`
reads it, under no inherited clip coverage) splices its
children into its parent in every frame. They keep the hardware scissor in
force, which with no clip coverage behind it is a partial frame's damage and
cuts them as it would cut the layer. A partial frame therefore makes no
offscreen that a full frame does not, and a backdrop under such a layer reads
the parent in both (`a_backdrop_filter_in_a_clipped_layer_reads_only_inside_the_clip`).
Every other layer leaves its children unscissored, since a filter under it
may read past the scissor, and cuts its composite instead.

Future optimizations include bounded mask atlases, reuse keyed by immutable
expression plus target mapping, and workload benchmarks. These require measured
benefit and completion-safe resource ownership. The clip quotas do not constitute
a whole-engine memory cap: DrawItem allocation metadata and other
excluded recording payloads remain known admission limits to address.

### 21. Layer effects record once and replay against their containing target

Problem: window traversal intercepted masks and backdrop filters, while public
headless capture silently used incomplete generic handlers. A temporary mask
backend omitted nested effect support. Flushing a backdrop during recording
could read the root attachment while its preceding siblings belonged to an
isolated group. These are observable ordering errors, not backend preferences.

Alternatives: giving every recursive capture another renderer preserves duplicate
traversal, submission and ownership paths. A dedicated shader-mask pipeline also
duplicates shader evaluation and blend operators. Instead, traversal records one
ordered stream. A shader mask is an explicitly isolated group whose final draw
combines the shader source with the child destination; restoring that group uses
SrcOver. Backdrop filtering is an ordered item that reads the active replay target
before its children. Window and public headless capture use the same visitor,
including linked-follower resolution.

Contract: inherited clip membership belongs to the group composite once. Mask
bounds are captured with their affine transform. The terminal shader geometry
covers the attachment independently of those bounds, preserving shader coordinates
without introducing a second antialiasing edge. Unsupported shader or filter input
is a typed error, never a successful fallback to different pixels. Singular bounds
have empty output. Nested effects must be admitted before recursive replay so a
layer tree cannot cause an unbounded effect call stack.

Backdrop desired output, required input and write clip are distinct. Blur reads
its actual kernel halo from the containing target, including pixels outside the
output clip, and writes only the bounded output under the inherited clip. Outside
the attachment the source is transparent (decal). During a managed surface resize
transient, output and input reads are bounded by the intersection of the recorded
viewport and the acquired attachment. The composite uses the actual attachment
extent so a copied texel is written in the same device coordinate system. The
public texture-target API still requires matching extents. Sigma remains two-dimensional;
a transform must either preserve the implemented kernel semantics or be refused.
Partial-frame damage may constrain writes but must not truncate input dependencies.
Inside a layer whose composite a clip cuts (a `Clip::AntiAliasWithSaveLayer`
clip, or any clip above an opacity, colour-filter or blend layer), the layer's
children draw unclipped and the clip cuts the composite once; the scene's cull
skips a node that clip hides. So a backdrop filter there reads and writes only
inside the whole pixels those composite clips show (`LayerCompositor::composite_clip_bounds`,
each layer's clip rounded out before the next meets it, as the scene rounds each clip on
the chain from the surface to a node
when it culls: a pixel an anti-aliased clip's edge covers in
part shows what lies in it), which an image filter between the clip and the filter
widens to the input it requires; past that bound the source is transparent, as past
the attachment, and a grouped filter that writes nothing there does not capture. The
bound takes in a partial frame's damage scissor as well, which truncates nothing:
damage that meets a backdrop takes its whole read into one rect of the region
(ADR-0304 §6). `a_backdrop_filter_in_a_clipped_layer_reads_only_inside_the_clip`,
`a_backdrop_filter_under_an_image_filter_draws_what_the_filter_spreads_into_the_clip`
and `a_backdrop_filter_filters_the_pixel_a_clip_edge_shows_in_part` read it back.
Allocations and captured records remain owned by the existing DeviceDomain and
frame admission/completion protocol; there is no nested submission owner.

`ImageFilter::Transform` lowers on both `ImageFilterLayer` and `BackdropFilterLayer`
through `apply_resample`, evaluating nearest, bilinear, or separable 16-tap
Mitchell-Netravali bicubic (`ImageSampling::Cubic`) sampling over an invertible
2D affine map: device pixel `p` shows the source at `M · F⁻¹ · M⁻¹ (p)`, with `M`
the layer's device transform and `F` the filter's local map. A singular or
overflowing map fails with a typed geometry error, never a frame drawn without
the transform. On `BackdropFilterLayer` the output is cropped to the part that
maps within `reach` of the readable area, with `ceil(reach)` transparent pad
texels past the attachment edge. Damage follows what it reads: `flui-layer`'s
differ grows the reach by `ImageSampling::reach` to where the inverse sends its bounds.
`magnified_backdrop_doubles_the_stripes_it_covers` reads the stripes back on
the Vulkan and GL paths.

Reference check: Skia's `getInputBounds` and `getOutputBounds` deliberately answer
different questions; Impeller's entity pass reads its current pass texture before
rendering backdrop-filter children. These support separate footprints and ordered
execution, without adopting their APIs or scene models. Sources and limits are in
[the effect research](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/engine-effect-footprints-research.ru.md).
`layer_effects_capture_as_specified` reads back nested masks and backdrop groups,
shader source/child destination order, followers, fractional DPR, affine linear/
radial/sweep gradients, both blur axes, attachment-edge decal and whole-target
partial/full equivalence. Its failure matrix preserves the first error and renders
the next valid frame after unsupported shaders, missing textures, excessive depth
and excessive sampling work. Disabling backdrop dependency expansion makes pixel
(28,25) stale in the partial/full witness; the unchanged test fails on the pixels.

Gradient instances retain local extents plus an affine matrix; the local origin
is transformed in f64 before packing, preserving small shapes at large offsets.
Cropped replay composes the attachment rebase with that matrix. Rounded coverage
uses derivatives without a fixed local-distance cutoff. Nonrepresentable matrix
packing is refused. A sweep gradient keeps its signed parameter: inside `[0, 2*PI]` an angle
before `start_angle` gives `t < 0` and one past `end_angle` gives `t > 1`, which the tile mode
clamps, repeats, mirrors or leaves out, as Skia and Impeller do; a sweep that crosses the +X seam
(an end past `2*PI` or below `0`) unwraps across it, cutting at the start for a sweep of a full
turn or more, so a complete turn remains a gradient
(`sector_sweep_gradients_with_nonzero_start_clamp_and_decal_correctly`,
`sweeps_past_the_seam_backward_and_past_a_full_turn_read_back_their_parameter`). The
phase is reduced modulo TAU in f64
before packing. Linear gradients carry a local affine parameter `t = a*x + b*y + c`,
computed in f64, instead of subtracting distant f32 endpoints per fragment.
`large_sweep_phase_preserves_pixels` and `distant_linear_projection_preserves_pixels`
compare direct and masked ordinary/advanced draws against small-coordinate references.
Mask shader admission currently supports
solid and Clamp linear/radial/sweep gradients without radial focal parameters;
unsupported tiling, nonfinite parameters and invalid effective stops are errors.
Ordinary and advanced gradient draws also validate rebased numeric payloads and
effective stop order before admitting stop storage. Finite inputs whose packed shader
intermediates overflow, or whose nonzero sweep span collapses, are refused too.
Device vertex input uses
13 attributes, including the quad, by grouping adjacent geometry and stop fields.

Before partial clear, input-dependency closure expands repaint conservatively.
It may overestimate clips and isolated groups; after 64 expansion scans it chooses
a full repaint rather than unbounded planning work. Effect nesting is limited to
64 and cumulative backdrop sampling to one billion taps per frame. These are
engine work limits, not a driver VRAM guarantee. Backdrop supports axis-preserving
Gaussian transforms and encoded SDR UNorm targets. The axis test admits only
per-column f64 roundoff (eight machine epsilons) so public quarter-turn rotations
work; `quarter_turn_backdrops_match_baked_axes` compares their anisotropic output
with baked device-space references and rejects a meaningful non-axis rotation.
Directional affine blur,
foreground input outside the viewport and backdrop filter chains remain open.

The [scene renderer example](../../packages/flui-hot-reload/examples/scene_render.rs) accepts `--effects`
for a native six-panel gallery and `--capture-effects <PNG path>` for the same
scene through headless capture. With feature `testing` and
`FLUI_READBACK_DUMP_DIR` set, `layer_effects_capture_as_specified` also writes
named direct/mask, full/partial, scaled/rebased and follower-state PNG witnesses.
Screenshots complement the numerical readbacks; they do not replace them.
The `golden` test target holds one frame of each render domain exactly against the
references in `tests/goldens/`, drawn on the one adapter `goldens.toml` names (ADR-0400 §6,
[testing](../../docs/testing.md#engine-goldens)); `HeadlessRenderer::adapter_info` (feature
`testing`) reports the adapter a frame was drawn on.

### 22. The raster seam's outcome enums are closed

`PresentOutcome`, `SendOutcome` and `FrameStatus` carry no enum-level
`#[non_exhaustive]`, for ADR-0068 §2's reason: the raster host in `flui-app`
turns each into a frame verdict or a stamp, and a variant added later must stop
compiling at that match instead of falling into a default that drops owed work.
Each carries its `#[expect(clippy::exhaustive_enums, reason = "…")]`.


### 23. A slot draws a moving scene again at each tick of its cadence ([ADR-0439 §3, §5](../../docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md))

`RasterBackend::render` takes the time its scene's tracks are sampled at. The painter holds it
for the frame (`FramePainter::sample_tracks_at`); `open_transform_layer` lowers
`TransformLayer::sample` at it and an opacity layer `alpha_at`, in `render` and `cleanup` alike.
A reader that names no time, the headless renderer and a lent scene, samples at
`TrackTime::REST`.

A frame that carries a cadence and a track is drawn at the cadence's newest tick at or before the
executor's clock. While a track still moves there the slot keeps the frame
(`executor/tracks.rs`, `TrackedScene`) and `RasterExecutor::step` draws it again at each newer
tick, in full (`FullReason::TrackSampled`), with no frame from the owner; a raster thread waits
for a ring or the next tick, whichever is first. A tick writes no settlement. The kept frame is
dropped, and the ticks end, when the last track settles (the slot's record then holds a
`TrackSettled`), when the owner's next frame is taken, when the slot is hidden or configured
again, and when a tick's render fails or panics, which leaves the failure in the slot's record.
Dropping it loses nothing: the owner's next frame draws the same tracks at its own tick. Tests:
`tests/tracks.rs`, `a_track_tick_allocates_nothing` and
`a_tracked_layer_is_drawn_at_its_tracks_value_at_the_sampled_time`.

### 24. A context gives memory back on pressure, when no slot is shown, and when its executor stands idle

Three triggers release GPU and CPU memory between frames, each on the executor's mutator:

| Trigger | Call | What goes |
|---------|------|-----------|
| A memory-pressure notice, coalesced to the strongest level and applied before the next frame (ADR-0305) | `RasterBackend::reclaim(level)` | `Moderate`: free vertex and index buffers, oversized uniform rings, idle layer targets, cached paths, image textures not drawn in the last frame; the recording epoch advances, so the next frame records every chunk again. `Critical`: every pool and cache, the glyph atlas, the image atlas texture, fragment programs and the presentation pipelines |
| No slot is shown: the last shown slot hidden or detached | `FramePainter::reclaim_transient_pools`, from `GpuContext::set_visibility` and `detach` | the transient pools (`ReclaimMode::Transient`): pooled buffers and uniform rings, idle layer targets, the frame graph's and the replay's held transients, clip masks, batch and segment scratch, and what a `Moderate` notice takes of the colour LUTs and of the 3D scenes (attachments, the shadow map, meshes no recent frame drew) |
| No slot has drawn a frame or a tick for `IDLE_RECLAIM_AFTER` (10 s) on the executor's clock | `RasterBackend::reclaim_transient`, once per idle stretch (`executor/idle.rs`) | the same transient pools |

The transient release keeps the 2D recordings, the glyph atlas, the pipelines and the image textures,
so the first frame after it refills the pools and re-records nothing
(`an_idle_reclaim_empties_the_transient_pools_and_the_next_frame_replays`). The idle trigger is
not a `Moderate` pressure reclaim: that one advances the recording epoch and evicts images, so
a hover or a caret blink after an idle stretch would record and upload the whole scene again, a
cost a pressure notice justifies and the passing of time does not.

`RasterExecutor` holds the idle state (`Idle::Since` the last draw, or `Released`). A draw is a
render that reached the painter (`Drawn::painted`), for a frame, a tick of a tracked scene and a
scene lent to `render_immediate` alike: one that was shown, that panicked, or that the backend
refused with its surface kept. A frame of a slot that is not shown or stamped for another surface,
and a draw the surface turned away (an occluded window, a lost or dropped surface), painted
nothing and is none
(`a_draw_counts_toward_the_idle_release_only_when_it_reached_the_painter`). A turn in which a
slot drew moves the deadline; the turn at or past it marks the release taken and then asks for it,
so a release that panics resumes from that turn and is not asked again. The executor starts
released, so one that never drew owes nothing, and a turn of a released executor reads no clock.
`RasterExecutor::idle_release_at` answers the deadline. A raster thread waits for it with its
rebuild and its next tick. An inline owner reads it from the executor, so a turn that unwound
loses none: in flui-app it is part of the loop's turn deadline (`AppRuntime::turn_deadline`), a
release that becomes owed asks the loop for one owner turn so that a loop which reads that
deadline only after such a turn reads it, the
owner's turn at that instant turns the executor (`RasterHost::release_idle`), and no window is
asked for a frame. Tests:
`a_slot_that_draws_nothing_for_the_idle_time_gives_the_transient_pools_back_once`,
`a_tick_drawn_holds_the_idle_release_off`,
`a_raster_thread_gives_its_transient_pools_back_once_its_slots_stand_idle`,
`an_inline_executors_idle_release_is_the_owners_turns_and_no_frames` and
`the_owners_turn_at_the_idle_release_gives_the_pools_back`.

### Reflected and scaled primitive bounds remain local

The baked rectangle fast path requires a positive axis-aligned scale. Reflections
keep positive local extents and the full affine transform. Rounded rectangles
bake only pure translation: scaling must transform the radii together with the
shape, and reflection must preserve each corner's identity. The affine path
rebases the local origin in f64 before packing the positive extents into f32.
`reflected_shapes_and_scaled_radii_match_baked` compares reflections, asymmetric
corners, scaled radii and a distant reflected origin against independently baked
shapes. This does not implement elliptical local corner radii, which still use
the existing per-corner maximum-radius approximation.

## Clip membership compilation

The clip mask retains its common 8x8 AA sample grid. Hard leaves evaluate the
pixel center; an all-hard chain uses one sample. The sample count is supplied
in the immutable mapping uniform rather than fixed nested shader loops.

Membership pipelines specialize only on geometry: rectangles, curves with
rectangles, or the general path/mixed case. These three entries share the
same bind-group layout and shader module; pipeline constants remove unreachable
path and corner evaluation before driver compilation. No cache key contains
coordinates, node count, edge count or sample count. A window's warm-up builds
all three ahead of the frames (ADR-0420 §2); one a frame has to build itself
is admitted as a prepared object before creation.

A mask resolves its uniform interior without sampling. `uniform_interior`
finds, from the tape and mapping the shader reads in their `f32` values, two boxes
of mask pixels each of whose samples (the 8x8 grid at `(k + ½) / 8` of a pixel
and its centre, so within a sixteenth of the pixel's edges) lies inside every
intersected node (a
rectangle's bounds in both, and a rounded rectangle's or superellipse's larger arm
in the first and its other arm in the second, so one rounded rectangle leaves the
cross of its arms and only its corners sample) and outside every subtracted
node's bounds, by more than
the rounding of the shader's `f32` arithmetic. The shader returns full coverage
there, which is what all 64 samples resolve to, and admission charges one unit
for each such pixel. Rotated or skewed mappings, path nodes and non-finite
values have no interior and sample every pixel. Caller and pipeline derive the
work from the same function (`membership_work`), so the interior admitted is
the interior skipped. `the_uniform_interior_is_where_every_sample_is_inside`
evaluates every interior pixel through an `f32` mirror of the shader, and
`an_antialiased_clip_resolves_its_interior_without_sampling` admits a
window-sized clip at sixteen antialiased leaves (frame and full-surface group)
and reads six clip shapes back byte for byte against the same scene with the
interior turned off.

`clip_layers_read_back_as_the_clip_contract_specifies` pins hard/AA and mixed
clips, curved membership, fill rules, transformed paths, subtraction, invalid
payload recovery and full-HD hard clipping. Its private quota row also refuses
mask and first-pipeline preparation under competing occupancy, completes a
valid clip on the same owner after refusal, and admits repeated use without
charging pipeline creation again. The existing
`offscreen_resource_cache` benchmark includes `clip_first_use_prepare_submit_wait`
for rectangles, curves, paths and mixed tapes. `FLUI_BENCH_FALLBACK=1` requires a
software adapter for that group and prints its identity. Timing includes first
clip preparation, submission and completion; painter construction is outside
the timed interval. It is not a steady-frame throughput measurement.

### Repeated images crop natural tiles and cannot stall recording

Repeated axes retain the image's natural pixel extent in logical coordinates.
The final tile crops the source UV extent, including atlas remapping, instead
of squeezing the whole source image into a smaller destination. Ordinary and
advanced blend routes consume the same tile bounds and UVs; advanced repeats
remain one isolated shape so all tiles blend against the same backdrop.
`NoRepeat` keeps the single-image route.

A repeated draw with nonfinite or reversed destination edges, an overflowing
extent, or an edge that cannot advance in `f64` is omitted as a whole. This is
a primitive omission, not a sticky frame error. Non-advanced repeats append
inline into the active `DrawSegment` behind a `CachedImageCheckpoint` (recording
the clip lazily on the first valid tile) so shared-atlas tiles and icons coalesce
into one render pass without splitting segments; a later stalled edge restores
`cached_images`, `runs`, and `clip_table` while shrinking oversized transient
buffers above 512 KiB. Advanced-blend repeats accumulate in an empty sibling
segment and publish one `AdvancedShape` so all tiles blend against the same
backdrop; dropping that sibling on refusal releases its charged arena capacity
and live elements. The texture cache may still retain the loaded image, as caches
are outside recording admission.

A recording quota failure is different: it remains the existing sticky frame
error, and traversal stops immediately after refusal. The shared recording
budget bounds appended tile work; there is no separate tile-count cap or
floating-point-to-integer count conversion. A new frame recovers the budget.

`painter_images_and_offscreen_results_read_back_as_specified` includes named
X, Y and two-axis crop and late-stall rows for SrcOver and Multiply. The crop
rows render into an actual readable texture, check the terminal source prefix,
full-tile suffix, prior content outside the destination and a later overlapping
draw. Stall rows rebase two representable local edges into visible pixels
before the third stalls at `2^53`, then check that the prefix did not escape and
a healthy sibling draws. Ordinary and advanced quota and nonfinite rows cover
sticky next-frame recovery and omission respectively.

Potentially nonterminating counterfactuals reexecute the existing painter test
binary in a child. Device and target preparation signal readiness before the
public recording call; recording has a five-second deadline, while preparation
and subsequent GPU readback have separate deadlines. The parent kills and reaps
a hung child and the family continues to later named rows. No adapter skip is
added. A private zero-capacity recording seam is necessary for the quota rows;
the rendering and next-frame recovery operations remain the public painter API.


### Image regions preserve affine placement, Paint and clip coverage

ADR-0115 carries the source texel rectangle separately from logical destination
and optional fitted repeat placement. The image batcher maps all four corners
through a finite affine matrix, narrows the origin and basis vectors once, and
uses the resulting quad for GPU placement and replay bounds. Sprite transforms
compose with the ambient matrix instead of extracting only their translation.
Existing offscreen and SSAA rectangle constructors supply axis-aligned bases.
Attachment rebasing retains its separate attachment-to-root map.

Cached image runs record their fixed blend mode. An advanced image operation
records SrcOver internally and applies its operator once to the completed group.
Filters process decoded straight channels before tinting; decoded mip-0 linear taps
are premultiplied before interpolation (`source_mode = 2`), and hardware-sampled
mipmapped or block-compressed straight textures premultiply post-fetch through
`filterSourceTexel` (`source_mode = 3`). Optional Paint multiplies RGB and alpha.
UV crops map through the actual cache atlas region without a half-texel inset.

Under fractional clips, destination-sensitive image modes use the existing
portable compositor even when the adapter exposes dual-source blending. The
image isolation pipeline writes sampled premultiplied color and geometric
coverage to separate attachments. Transparent source pixels carry clip coverage
and therefore replace the destination where Src requires it; pixels outside the
coverage preserve the destination. No additional image raster backend exists.

The existing `painter_images_and_offscreen_results_read_back_as_specified`
family contains `ambient_shear`, `rotated_uv`, `tint_and_alpha`,
`src_transparency` and `feathered_src_transparency`. The feathered row measures
coverage with an opaque SrcOver image on a transparent target, then checks a
transparent Src image against the retained destination at partial-coverage
pixels, together with untouched outside content and a later draw. These GPU
rows use the private readable-target seam because a public window surface
cannot be sampled by an integration consumer; recording is the public painter
API and the isolation is the actual production replay path.


`decoration_cover`, `decoration_filter_opacity`, `decoration_repeat_phase` and
`canvas_image_paint` invoke the public painting producers and replay their
recorded commands. `render_image_scaled_cover` mounts a real RenderImage through
RenderTester and captures its actual layer tree; `render_image_natural_crop`
also pins an oversized natural-scale crop. Both visible crop color and
pixels outside the allocated box distinguish the producer defect. Engine dev
edges on objects and rendering's testing feature exist for this consumer path.
`render_image_subnormal_scale_cover` repeats the crop with the smallest positive
scale: a bounded image must preserve its crop rather than disappear after
overflowing an intermediate logical extent.
`standalone_source_crop`, `atlas_affine_and_paint`, `advanced_affine` and
`degenerate_image_quad_keeps_sibling` cover source region/texture layout, sprite and
advanced placement, and deliberate zero-area image-quad omission with a healthy
next draw. They are rows of the same GPU family, rather than separate targets.

The texture instance also carries original-image UV bounds at location 11.
Decoded atlas images set these to their full loaded image region; external,
offscreen and SSAA constructors keep full-texture bounds. Manual straight taps
clamp at the original-image texel edge, not the crop edge, so adjacent texels
inside an image remain part of an internal fractional crop's filter footprint.
`packed_original_edge` and `standalone_original_edge` draw equivalent opaque
source crops at the same scale and check original edge samples and outside
pixels. Removing the original bounds affects the packed row while leaving the
standalone row healthy. This changes sampling admission, not atlas allocation.

### Radial gradients interpolate two circles

ADR-0116 defines the focal/initial and outer circles, greatest admissible root,
transparent no-solution coverage and existing tiling modes. Both ordinary and
advanced recording use one validated packed-circle admission. Radial vertex
inputs use 13 actual attributes (quad location 0 plus instance locations 2..13);
linear and sweep use 12. Mask gradients keep their explicit Clamp/no-focal
support. `layer_effects_capture_as_specified` includes the focal, initial-radius,
concentric/linear/repeated-root/cone, tiling, decoration, affine and refusal/recovery
readback rows. CPU geometry normalization and computed shader roots retain their
documented numeric limits; exact conical geometry at every floating range is
not promised.
