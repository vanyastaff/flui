//! Test and benchmark support for code that drives the raster executor without
//! a GPU (ADR-0243: the fake sits beside its contract, [`RasterBackend`]), plus
//! internal renderer types re-exported strictly for benches and allocation tests.

pub use crate::blit::SurfaceBlitter;
pub use crate::device::encoder::FrameEncoder;
pub use crate::device::timestamps::PassTime;
pub use crate::painter::FramePainter;
pub use crate::record::path_cache::{PathCache, TessellationKey};
pub use crate::resources::external_textures::{
    ExternalAlpha, ExternalColorEncoding, ExternalSampling, ExternalTextureDescriptor,
    ExternalTextureEntry, ExternalTextureRegistry,
};

/// Seals the painter's active segment into its draw list so an integration
/// test can exercise multi-segment frame replay directly.
pub fn finish_segment_for_testing(painter: &mut FramePainter) {
    painter.finish_current_segment();
}

/// Applies external texture frame uploads and retirements directly to `painter`.
///
/// # Errors
/// Returns the first rejected frame update, while applying all remaining valid updates.
pub fn apply_texture_updates_for_testing(
    painter: &mut FramePainter,
    updates: flui_layer::TextureUpdates,
) -> crate::error::Result<()> {
    painter.apply_texture_updates(updates)
}

/// Records a cached image draw directly on `painter` for integration tests.
pub fn draw_image_for_testing(
    painter: &mut FramePainter,
    image: &flui_painting::paint::Image,
    dst: flui_foundation::geometry::Rect<f64>,
) {
    let src = flui_foundation::geometry::Rect::from_xywh(
        0.0,
        0.0,
        f64::from(image.width()),
        f64::from(image.height()),
    );
    painter.draw_image_region(
        image,
        src,
        dst,
        None,
        flui_painting::paint::ImageRepeat::NoRepeat,
        None,
        None,
    );
}

/// Warms the frame graph and a `TexturePool` over two frames, then invokes
/// `measure` with a step closure that lowers a frame's stages (an image
/// filter's input, its blur, morphology and colour matrix, and a path
/// shadow's tile, and a layer's content and its colour matrix and gamma
/// filters), compiles them, materializes the aliased slots and releases
/// them (ADR-0429).
///
/// # Panics
/// Panics if the lowered frame graph fails to compile.
pub fn measure_warm_render_graph<R>(
    device: &Arc<wgpu::Device>,
    measure: impl FnOnce(&mut dyn FnMut()) -> R,
) -> R {
    use crate::graph::FrameGraph;
    use crate::pixel_space::AttachmentOrigin;
    use crate::record::command_ir::{ChainStep, ImageFilterPass, MorphOp};
    use crate::record::stage_geometry::ShadowTile;
    use crate::resources::texture_pool::{MAX_IDLE, TexturePool};
    use flui_foundation::geometry::Rect;

    let mut frame = FrameGraph::default();
    let mut pool = TexturePool::with_capacity(Arc::clone(device), MAX_IDLE);
    let passes = [
        ImageFilterPass::Blur {
            sigma_x: 4.0,
            sigma_y: 4.0,
            correlation: 0.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        },
        ImageFilterPass::Morph {
            radius: [2.0; 2],
            op: MorphOp::Dilate,
        },
        ImageFilterPass::ColorMatrix(flui_painting::paint::ColorMatrix::new([0.0; 20])),
    ];
    let steps = [ChainStep::in_place((128, 128)); 3];
    let layer_filters: crate::record::command_ir::LayerFilterChain = smallvec::smallvec![
        crate::record::command_ir::LayerFilter::ColorMatrix(
            flui_painting::paint::ColorMatrix::new([0.0; 20])
        ),
        crate::record::command_ir::LayerFilter::Gamma(
            crate::record::command_ir::GammaDirection::SrgbToLinear,
        ),
    ];
    let attachment = (AttachmentOrigin::ROOT, (256, 256));
    let tile = ShadowTile::plan(
        Rect::from_ltrb(20.0, 20.0, 60.0, 60.0),
        flui_painting::paint::ImageFilter::device_sigma(
            [flui_painting::paint::FilterLength::new(4.0); 2],
            &flui_foundation::geometry::Matrix4::IDENTITY,
        ),
        [0.0, 2.0],
        Rect::from_ltrb(0.0, 0.0, 256.0, 256.0),
        8192,
    );

    let mut step = || {
        let mut builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192);
        let target = builder.import_attachment("target");
        let input = builder.filter_input((128, 128));
        let _ = builder.shadow_tile(tile, attachment, input.texture());
        let _ = builder.filter_chain(input, &passes, &steps, target);
        let content = builder.filter_input((96, 96));
        let _ = builder.layer_chain(content, &layer_filters, (96, 96), target);
        frame.finish(&mut pool).expect("valid frame graph");
        frame.release();
    };

    step();
    step();
    measure(&mut step)
}

/// Warms a `FrameGraph` and a `TexturePool` over
/// **one** frame of exactly 200 transient textures (30 three-pass filter stages
/// of 6 transients each, 6 nested path-shadow tiles of 3 transients each, and
/// 1 fused four-filter layer stage of 2 transients), then invokes `measure`
/// with a step that lowers, compiles, materializes and releases the next
/// 200-transient frame.
///
/// Also warms a 200-transient `RenderGraph` whose texture handles are touched in
/// permuted step order (`(step * 73) % 200`, breaking ascending/descending run
/// order so any allocating merge sort shows up on the warm step) over **one**
/// frame and invokes the step inside `measure`.
///
/// # Panics
/// Panics if either 200-transient graph fails to compile, declares a transient
/// count other than `200`, or creates a GPU texture on the warm step.
pub fn measure_warm_frame_graph_200_transients<R>(
    device: &Arc<wgpu::Device>,
    measure: impl FnOnce(&mut dyn FnMut()) -> R,
) -> R {
    const TRANSIENT_COUNT: usize = 200;

    use crate::graph::{
        FrameGraph, PassKind, RenderGraph, TextureHandle, TransientBindings, TransientTextureDesc,
    };
    use crate::pixel_space::AttachmentOrigin;
    use crate::record::command_ir::{
        ChainStep, GammaDirection, ImageFilterPass, LayerFilter, MorphOp,
    };
    use crate::record::stage_geometry::ShadowTile;
    use crate::resources::texture_pool::{MAX_IDLE, TexturePool};
    use flui_foundation::geometry::Rect;

    let mut frame = FrameGraph::default();
    let mut frame_pool = TexturePool::with_capacity(Arc::clone(device), MAX_IDLE);
    let passes = [
        ImageFilterPass::Blur {
            sigma_x: 2.0,
            sigma_y: 2.0,
            correlation: 0.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        },
        ImageFilterPass::Morph {
            radius: [2.0; 2],
            op: MorphOp::Dilate,
        },
        ImageFilterPass::ColorMatrix(flui_painting::paint::ColorMatrix::new([0.0; 20])),
    ];
    let steps = [ChainStep::in_place((128, 128)); 3];
    let layer_filters: crate::record::command_ir::LayerFilterChain = smallvec::smallvec![
        LayerFilter::ColorMatrix(flui_painting::paint::ColorMatrix::new([0.0; 20])),
        LayerFilter::Gamma(GammaDirection::SrgbToLinear),
        LayerFilter::ColorMatrix(flui_painting::paint::ColorMatrix::new([0.0; 20])),
        LayerFilter::Gamma(GammaDirection::LinearToSrgb),
    ];
    let attachment = (AttachmentOrigin::ROOT, (256, 256));
    let tile = ShadowTile::plan(
        Rect::from_ltrb(20.0, 20.0, 60.0, 60.0),
        flui_painting::paint::ImageFilter::device_sigma(
            [flui_painting::paint::FilterLength::new(4.0); 2],
            &flui_foundation::geometry::Matrix4::IDENTITY,
        ),
        [0.0, 2.0],
        Rect::from_ltrb(0.0, 0.0, 256.0, 256.0),
        8192,
    );

    let mut permuted_graph = RenderGraph::default();
    let mut permuted_bindings = TransientBindings::default();
    let mut permuted_pool = TexturePool::with_capacity(Arc::clone(device), 4);
    let desc = TransientTextureDesc {
        width: 64,
        height: 64,
        format: wgpu::TextureFormat::Rgba8Unorm,
    };

    let mut warmed = false;
    let mut step = || {
        // 1. FrameGraph lowering + compile + materialize + release of 200 transients:
        //    30 * 6 (filter input + 2 blur + 2 morph + 1 matrix)
        //  +  6 * 3 (nested path-shadow mask + two blurs)
        //  +  1 * 2 (layer content + 1 fused 4-stage color chain) = 200 transients.
        let mut builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192);
        let target = builder.import_attachment("target");
        for idx in 0..30 {
            let input = builder.filter_input((128, 128));
            if idx < 6 {
                let _ = builder.shadow_tile(tile, attachment, input.texture());
            }
            let _ = builder.filter_chain(input, &passes, &steps, target);
        }
        let content = builder.filter_input((96, 96));
        let _ = builder.layer_chain(content, &layer_filters, (96, 96), target);
        frame
            .finish(&mut frame_pool)
            .expect("valid 200-transient frame graph");
        assert_eq!(
            frame.graph().textures_and_schedule().1.transients.len(),
            TRANSIENT_COUNT,
            "FrameGraph must schedule all 200 transient textures"
        );
        frame.release();

        // 2. Permuted 200-transient RenderGraph: `gcd(73, 200) == 1` visits all
        //    200 handles in non-monotonic order so `LivenessInterval::first_step`
        //    requires multi-run sorting in `compile_graph`.
        permuted_graph.reset();
        let surface = permuted_graph.import_texture("surface", true);
        let mut handles = [TextureHandle(0); TRANSIENT_COUNT];
        for slot in &mut handles {
            *slot = permuted_graph.create_transient("permuted_stage", desc);
        }
        let mut prev = handles[0];
        permuted_graph.add_pass("seed", PassKind::Render2d, |b| {
            b.write_color(prev, Some(wgpu::Color::TRANSPARENT));
        });
        for step_idx in 1..TRANSIENT_COUNT {
            let next = handles[(step_idx * 73) % TRANSIENT_COUNT];
            permuted_graph.add_pass("stage", PassKind::Filter, |b| {
                b.read(prev).write_color(next, None);
            });
            prev = next;
        }
        permuted_graph.add_pass("present", PassKind::Composite, |b| {
            b.read(prev).write_color(surface, None);
        });
        let _ = permuted_graph
            .compile()
            .expect("valid permuted 200-transient DAG");
        let (textures, schedule) = permuted_graph.textures_and_schedule();
        assert_eq!(schedule.transients.len(), TRANSIENT_COUNT);
        permuted_bindings.materialize(textures, schedule, &mut permuted_pool);
        assert_eq!(permuted_bindings.physical_count(), 2);
        permuted_bindings.release();

        if warmed {
            assert_eq!(
                frame_pool.take_creations(),
                0,
                "warm 200-transient FrameGraph must create 0 GPU textures"
            );
            assert_eq!(
                permuted_pool.take_creations(),
                0,
                "warm 200-transient permuted RenderGraph must create 0 GPU textures"
            );
        } else {
            let _ = frame_pool.take_creations();
            let _ = permuted_pool.take_creations();
            warmed = true;
        }
    };

    // Exactly 1 warm-up frame settles all graph, scratch, schedule, and pool capacities.
    step();
    measure(&mut step)
}

/// Arms or disarms the pass scopes of `renderer`'s captures (ADR-0459 §1):
/// while armed, each capture on a device that writes timestamps times the
/// frame-graph passes that ask for a scope, and [`take_pass_times`] reads
/// them back.
///
/// # Errors
/// [`Error::FrameAlreadyActive`] if a capture is active.
pub fn arm_pass_scopes(renderer: &crate::HeadlessRenderer, armed: bool) -> crate::Result<()> {
    renderer.arm_pass_scopes(armed)
}

/// The pass times of `renderer`'s last capture read back under the current
/// arm, in the order the passes ran; none while disarmed or on a device
/// without timestamp queries.
///
/// # Errors
/// [`Error::FrameAlreadyActive`] if a capture is active.
pub fn take_pass_times(renderer: &crate::HeadlessRenderer) -> crate::Result<Vec<PassTime>> {
    renderer.take_pass_times()
}

/// Builds a slot's timestamp ring on `device`, warms its readback of a frame
/// with `passes` passes, their scopes `armed` or not, and invokes
/// `measure` with a step that reads one more frame back and takes its time
/// (ADR-0459 §1). `None`, and `measure` not invoked, on a device without
/// `TIMESTAMP_QUERY`, where no ring is built.
///
/// # Panics
/// When the step reads back no time for its frame.
pub fn measure_warm_timestamp_readback<R>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    armed: bool,
    passes: u32,
    measure: impl FnOnce(&mut dyn FnMut()) -> R,
) -> Option<R> {
    let mut ring = crate::device::timestamps::GpuTimestamps::try_new(device, queue)?;
    Some(ring.measure_warm_readback(armed, passes, measure))
}

/// Builds a [`GpuContext`](crate::GpuContext) on an offscreen hardware/software
/// GPU adapter for snapshot and executor integration tests.
///
/// Not on the web, whose one thread cannot wait for the adapter.
///
/// # Errors
/// Returns [`Error`] when no GPU adapter or device is available.
#[cfg(not(target_arch = "wasm32"))]
pub fn offscreen_gpu_context_for_testing() -> Result<crate::GpuContext> {
    pollster::block_on(crate::GpuContext::offscreen(wgpu::Features::empty()))
}

/// Builds a [`GpuContext`](crate::GpuContext) on wgpu's no-op backend whose
/// warm-up starts no thread and has the pipelines of an `Rgba8Unorm` window
/// to build, so allocation tests can measure
/// [`GpuContext::step_warmup`](crate::GpuContext::step_warmup) directly.
///
/// # Panics
/// Panics if the built-in no-op backend fails to provide an adapter or device.
#[must_use]
#[cfg(not(target_arch = "wasm32"))]
pub fn noop_context_for_step_warmup() -> crate::GpuContext {
    let display: Arc<dyn flui_platform::DisplayConnection> = Arc::new(FakeDisplay);
    let instance = noop_instance(&display);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("the no-op backend has an adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("step_warmup allocation test"),
        ..Default::default()
    }))
    .expect("the no-op adapter creates a device");
    let mut context = crate::GpuContext::from_device(
        instance,
        adapter,
        device,
        queue,
        crate::device::recipe::DeviceRecipe::Offscreen(wgpu::Features::empty()),
    );
    context.order_frames_on_no_thread(wgpu::TextureFormat::Rgba8Unorm);
    context
}

/// Orders the pipelines of a window drawing in `format` from `context`'s
/// warm-up, as a slot of another format does.
pub fn order_context_format(context: &mut crate::GpuContext, format: wgpu::TextureFormat) {
    context.order_frames_on_no_thread(format);
}

/// Invokes `measure` with a step that opens the error window of a frame on
/// `painter`'s device and closes it with no fault, as every frame's
/// submission scope does (ADR-0460 §1), after one warming step.
///
/// # Panics
/// Panics if the window keeps a fault: an error the device raised on this
/// thread while it was open.
pub fn measure_frame_error_window<R>(
    painter: &FramePainter,
    measure: impl FnOnce(&mut dyn FnMut()) -> R,
) -> R {
    let errors = painter.domain().frame_errors();
    let mut step = || {
        let window = errors.open();
        assert!(window.close().is_none(), "a clean window keeps no fault");
    };
    step();
    measure(&mut step)
}

/// Records `scene` into `painter` with the recording cache enabled, exposing
/// the full compositor walk and `DrawOp` routing path to allocation tests.
///
/// # Errors
/// Forwards any recording limit error reported by `FramePainter`.
pub fn record_scene_version(
    painter: &mut FramePainter,
    scene: &flui_layer::SceneVersion,
) -> crate::error::Result<()> {
    let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
    let _ = crate::layers::recorder::record_scene(
        scene,
        None,
        crate::record::cache::CachePolicy::Enabled,
        &mut dispatcher,
    )?;
    Ok(())
}

/// Records a fragment program's nine-cell past-box mesh fill into `painter`,
/// exposing `DrawBatcher::fill_past_box` to warm-frame allocation tests.
pub fn record_fill_past_box(
    painter: &mut FramePainter,
    uv_box: flui_foundation::geometry::Rect<f64>,
    cover: flui_foundation::geometry::Rect<f64>,
    paint: &flui_painting::paint::Paint,
) -> bool {
    painter.record_fill_past_box(uv_box, cover, paint)
}

/// Records `scene` into `painter` with `overlays` armed on `surface` (bypassing
/// `RecordingCache` so every chunk records), returning `(recorded_marks,
/// layer_bounds_marks)` for warm-frame allocation gates (ADR-0459 §4).
///
/// # Errors
/// Forwards any recording limit error reported by `FramePainter`.
pub fn record_scene_version_with_overlays(
    painter: &mut FramePainter,
    scene: &flui_layer::SceneVersion,
    overlays: flui_foundation::DebugOverlays,
    surface: (u32, u32),
    extra_layer_bounds: &[flui_foundation::geometry::Rect<f64>],
) -> crate::error::Result<(usize, usize)> {
    if !overlays.is_empty() {
        painter.arm_overlay_marks(overlays, surface);
    }
    let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
    let _ = crate::layers::recorder::record_scene(
        scene,
        None,
        crate::record::cache::CachePolicy::Bypass,
        &mut dispatcher,
    )?;
    drop(dispatcher);
    for &bounds in extra_layer_bounds {
        painter.note_composited_layer_bounds(bounds);
    }
    let marks = painter.overlay_marks();
    Ok((marks.recorded().len(), marks.layer_bounds().len()))
}

/// Runs the dry `RetainedOverlay` `LAYER_BOUNDS` inspection walk on `scene`
/// (without replaying into a render target), returning how many layer-bounds
/// marks were collected (ADR-0459 §4).
///
/// # Errors
/// Forwards any recording limit or GPU error reported by the inspection walk.
pub fn inspect_scene_overlay_marks(
    painter: &mut FramePainter,
    scene: &flui_layer::Scene,
    surface: (u32, u32),
) -> crate::error::Result<usize> {
    painter.arm_overlay_marks(flui_foundation::DebugOverlays::LAYER_BOUNDS, surface);
    crate::frame::protocol::inspect_scene_overlay_marks(painter, scene)?;
    Ok(painter.overlay_marks().layer_bounds().len())
}

use std::{collections::VecDeque, sync::Arc, time::Duration};

use flui_foundation::{
    ManualClock,
    geometry::DeviceSize,
    memory::MemoryPressureLevel,
    panic::{CaughtPanic, catch},
    sync::{CrossThreadCondvar, CrossThreadMutex},
};
use flui_layer::{DamageRegion, Scene, TextureUpdates};
use flui_painting::paint::TextureId;
use flui_platform::{DisplayColor, SubpixelOrder};

use crate::{
    FrameLatency, PendingSurface,
    device::{DeviceRequestId, DeviceWaker},
    error::{Error, Result},
    executor::{
        FontReset, PresentOutcome, RasterBackend, RedrawOwed, ScopeEvent, SlotConfig,
        SlotFrameWaker, SlotId, SlotTarget,
    },
};

/// What a [`ScriptedSlots`] backend does on its next call of one kind.
#[derive(Debug)]
#[non_exhaustive]
pub enum ScriptedAnswer {
    /// Return this disposition (a render) or succeed (any other call).
    Answer(PresentOutcome),
    /// Return this error.
    Fail(Error),
    /// Panic.
    Panic,
    /// Panic after the frame's work raised this GPU fault, which the backend
    /// answers to [`RasterBackend::take_unwound_fault`] once (a render or a
    /// lent render).
    PanicAfterFault(flui_foundation::GpuFault),
}

/// The target an attach named, as a [`SlotCall`] records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttachedTarget {
    /// A window's surface.
    Window,
    /// An offscreen texture of this size and format.
    Offscreen(DeviceSize, wgpu::TextureFormat),
}

/// One call the executor made on a [`ScriptedSlots`] backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SlotCall {
    /// `attach`.
    Attach(SlotId, AttachedTarget),
    /// `resize`.
    Resize(SlotId, DeviceSize),
    /// `release`.
    Release(SlotId),
    /// `restore`.
    Restore(SlotId),
    /// `set_display_color`.
    DisplayColor(SlotId, DisplayColor),
    /// `set_subpixels`.
    Subpixels(SlotId, Option<SubpixelOrder>),
    /// `set_frame_latency`.
    FrameLatency(SlotId, FrameLatency),
    /// `set_swap_mode`.
    SwapMode(SlotId, flui_foundation::SwapMode),
    /// `set_debug_overlays`.
    DebugOverlays(SlotId, flui_foundation::DebugOverlays),
    /// `apply_textures`; [`ScriptedSlots::textures`] holds what it applied.
    Textures(SlotId),
    /// `render`, with the damage it was asked to repaint.
    Render(SlotId, DamageRegion),
    /// `render_immediate`, with its font reset policy; answered from the same script
    /// as `render`.
    Immediate(SlotId, FontReset),
    /// `frame_not_presented`: a frame settled without a present.
    NotPresented(SlotId, flui_platform::SettledFrames),
    /// `tick_not_presented`.
    TickNotPresented(SlotId),
    /// `detach`.
    Detach(SlotId),
    /// `reclaim`.
    Reclaim(MemoryPressureLevel),
    /// `reclaim_transient`.
    ReclaimTransient,
    /// `install_requested_device` of an answered request: one device
    /// rebuild.
    RebuildDevice,
    /// `adopt_device`; answered from the same script as a rebuild,
    /// where a failure is ignored, since adoption cannot fail.
    AdoptDevice,
    /// `apply_late_fault`: an asynchronous error scope answered with a GPU
    /// fault after its frame settled (ADR-0460 §1).
    LateFault(SlotId, flui_foundation::GpuFault),
    /// `keep_next_image`: the next frame must draw in full into the retained
    /// image (ADR-0472 §2).
    KeepNextImage(SlotId),
    /// `start_snapshot`: a ticketed snapshot copy was requested (ADR-0472 §1).
    Snapshot(
        SlotId,
        crate::executor::SnapshotTicket,
        Option<flui_foundation::geometry::DeviceRect>,
    ),
}

/// How [`ScriptedSlots`] answers the next `start_snapshot` call (ADR-0472).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ScriptedSnapshot {
    /// Answer immediately with `answer` (pixels or any `SnapshotRefusal`).
    Immediate(crate::executor::SnapshotAnswer),
    /// Hold the snapshot pending until
    /// [`ScriptedSlots::complete_pending_snapshot`] resolves it or
    /// `SNAPSHOT_MAP_DEADLINE` elapses.
    Pending,
    /// Hold the snapshot pending and drop its waker, simulating wgpu dropping
    /// a `map_async` callback during `Surface::configure` so it times out at
    /// `SNAPSHOT_MAP_DEADLINE`.
    DropCallback,
}

struct PendingScriptedSnapshot {
    slot: SlotId,
    ticket: crate::executor::SnapshotTicket,
    submitted_at: web_time::Instant,
    wake: Option<crate::executor::SnapshotWaker>,
    ready: Option<crate::executor::SnapshotAnswer>,
}

/// The texture ids one `apply_textures` call on a [`ScriptedSlots`] backend
/// was given.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AppliedTextures {
    /// The slot the updates were for.
    pub slot: SlotId,
    /// The textures that received a frame, in the order given, then those
    /// that received a surface.
    pub frames: Vec<TextureId>,
    /// The textures retired, in the order given.
    pub retired: Vec<TextureId>,
}

#[derive(Default)]
struct Script {
    calls: Vec<SlotCall>,
    /// The stamp of each frame rendered, in order.
    rendered_frames: Vec<flui_foundation::FrameStamp>,
    /// The time each render sampled its scene's tracks at, in order.
    sampled: Vec<(SlotId, flui_layer::TrackTime)>,
    attaches: VecDeque<ScriptedAnswer>,
    resizes: VecDeque<ScriptedAnswer>,
    restores: VecDeque<ScriptedAnswer>,
    renders: VecDeque<ScriptedAnswer>,
    debug_overlay_answers: VecDeque<ScriptedAnswer>,
    texture_answers: VecDeque<ScriptedAnswer>,
    textures: Vec<AppliedTextures>,
    /// The newest image of each texture each slot was given, until it
    /// retires or the slot detaches.
    kept: Vec<(SlotId, TextureId, flui_painting::paint::Image)>,
    rebuilds: VecDeque<ScriptedAnswer>,
    reclaims: VecDeque<ScriptedAnswer>,
    detaches: VecDeque<ScriptedAnswer>,
    /// The slots the next successful rebuild cannot present to.
    rebuild_refusals: Vec<(SlotId, Error)>,
    device_lost: bool,
    /// What `device_report` answers while the device renders.
    device_report: Option<crate::device::DeviceReport>,
    lose_in_next_render: bool,
    no_device_requests: bool,
    /// The interval each `tick_has_room` named, in order.
    tick_asks: Vec<std::time::Duration>,
    /// What answers `tick_has_room`; every tick has room without it.
    tick_room: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// GPU times each slot hands out, oldest first; `None` panics when
    /// taken.
    gpu_times: VecDeque<(SlotId, Option<crate::executor::GpuFrameTime>)>,
    /// Whether device requests wait for [`ScriptedSlots::answer_device_request`].
    hold_device_requests: bool,
    /// The device requests still asking, oldest first, with their wakes.
    held_requests: VecDeque<(DeviceRequestId, DeviceWaker)>,
    /// The device requests answered and not yet installed.
    answered_requests: Vec<DeviceRequestId>,
    /// How many of the owner's next probes answer no device.
    refused_probes: u32,
    /// The owner's probes run so far.
    probes: usize,
    /// The clock each rebuild advances, and by how much.
    rebuild_takes: Option<(ManualClock, Duration)>,
    /// What the next render waits on before it answers.
    render_hold: Option<HeldCall>,
    /// How many of the next renders take how long.
    slow_renders: (usize, Duration),
    /// What the next resize waits on before it answers.
    resize_hold: Option<HeldCall>,
    /// The hold of the next memory budget ([`ScriptedSlots::hold_next_memory_budget`]).
    budget_hold: Option<HeldCall>,
    /// What each presented render reports as its raster counters.
    counters: Option<crate::frame::protocol::RasterCounters>,
    /// The fault the last render that panicked raised before it unwound.
    unwound_fault: Option<flui_foundation::GpuFault>,
    /// Whether the next `lose_device` panics.
    lose_device_panics: bool,
    /// Whether the next `tick_not_presented` panics.
    tick_end_panics: bool,
    /// Whether the next `take_unwound_fault` panics.
    take_unwound_fault_panics: bool,
    /// The configuration each attach was given, oldest first.
    attach_configs: Vec<(SlotId, SlotConfig)>,
    /// The explicit memory budgets applied to the backend, oldest first.
    memory_budgets: Vec<Option<u64>>,
    /// What `present_grant` answers for every slot.
    present_grant: Option<flui_foundation::PresentGrant>,
    /// What the next calls of `owes_redraw` answer, oldest first.
    owes_redraw: VecDeque<Option<RedrawOwed>>,
    /// Whether the next `owes_redraw` panics.
    panic_in_owes_redraw: bool,
    /// The panic the last render left an entry out for, not taken yet.
    left_out_panic: Option<&'static str>,
    /// Whether the next `present_grant` panics.
    panic_in_present_grant: bool,
    /// Fragment programs currently registered on the backend, in order.
    registered_programs: Vec<crate::ProgramDraws>,
    /// Whether presented renders leave asynchronous WebGPU-style error scopes
    /// pending until [`ScriptedSlots::answer_error_scopes`].
    async_error_scopes: bool,
    /// Active per-slot asynchronous error-scope records for the current device.
    scope_answers: Vec<(SlotId, Arc<crate::device::error_scopes::ScopeAnswers>)>,
    /// In-flight scoped draws `(slot, epoch, draw_id, remaining, answers)` in
    /// render order, kept across detach and device rebuild so tests can resolve
    /// stale promises against closed records too.
    scope_draws: VecDeque<(
        SlotId,
        flui_foundation::FrameEpoch,
        u64,
        u8,
        Arc<crate::device::error_scopes::ScopeAnswers>,
    )>,
    /// Scripted snapshot dispositions, oldest first.
    snapshots: VecDeque<ScriptedSnapshot>,
    /// Pending scripted snapshot maps awaiting completion or timeout.
    pending_snapshots: Vec<PendingScriptedSnapshot>,
    /// Last presented frame stamp per slot, cleared on resize, release,
    /// restore, or detach.
    last_presented_stamp: Vec<(SlotId, flui_foundation::FrameStamp)>,
    /// Whether `keep_next_image` was requested for a slot.
    keep_image_slots: Vec<SlotId>,
}

/// The two ends a held call waits on: it tells the test it began, then
/// waits for the release.
struct HeldCall {
    began: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Script {
    /// How long the next render takes, by [`ScriptedSlots::slow_next_renders`].
    fn next_render_takes(&mut self) -> Duration {
        let (renders, time) = &mut self.slow_renders;
        if *renders == 0 {
            return Duration::ZERO;
        }
        *renders -= 1;
        *time
    }
}

/// The two ends of a held call: the backend's and the test's.
fn hold_call() -> (HeldCall, CallHold) {
    let (release, held) = std::sync::mpsc::channel();
    let (began, started) = std::sync::mpsc::channel();
    (
        HeldCall {
            began,
            release: held,
        },
        CallHold {
            _release: release,
            started,
        },
    )
}

/// Wait out `hold`, if the call was held.
fn wait_out(hold: Option<HeldCall>) {
    if let Some(HeldCall { began, release }) = hold {
        // A test that stopped watching does not hold the call up.
        let _told = began.send(());
        // Released or dropped: either way the call goes on.
        let _released = release.recv();
    }
}

/// A call a [`ScriptedSlots`] backend holds (a render, a resize or a memory budget): it
/// answers once this is released or dropped, so a raster thread stands for
/// one that does not answer.
#[derive(Debug)]
pub struct CallHold {
    _release: std::sync::mpsc::Sender<()>,
    started: std::sync::mpsc::Receiver<()>,
}

impl CallHold {
    /// Whether the held call began within `timeout`.
    #[must_use]
    pub fn has_begun_within(&self, timeout: Duration) -> bool {
        self.started.recv_timeout(timeout).is_ok()
    }

    /// Let the held call answer.
    pub fn release(self) {}
}

/// A [`RasterBackend`] with no GPU: it logs every call and answers from a
/// script, presenting and succeeding once the script is spent.
///
/// Clones share one script, so a test keeps a clone after handing one to the
/// executor, on the owner's thread or a raster thread.
#[derive(Clone, Default)]
pub struct ScriptedSlots {
    script: Arc<CrossThreadMutex<Script>>,
}

impl std::fmt::Debug for ScriptedSlots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedSlots")
            .field("calls", &self.script.lock().calls.len())
            .finish_non_exhaustive()
    }
}

impl ScriptedSlots {
    /// A backend whose every call succeeds and whose every render presents.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Hold the next resize until the answer is released or dropped.
    #[must_use = "dropping the hold releases the resize at once"]
    pub fn hold_next_resize(&self) -> CallHold {
        let (held, hold) = hold_call();
        self.script.lock().resize_hold = Some(held);
        hold
    }

    /// Hold the next render until the answer is released or dropped.
    #[must_use = "dropping the hold releases the render at once"]
    pub fn hold_next_render(&self) -> CallHold {
        let (held, hold) = hold_call();
        self.script.lock().render_hold = Some(held);
        hold
    }

    /// Hold the next memory budget until the answer is released or dropped.
    #[must_use = "dropping the hold releases the call at once"]
    pub fn hold_next_memory_budget(&self) -> CallHold {
        let (held, hold) = hold_call();
        self.script.lock().budget_hold = Some(held);
        hold
    }

    /// Have each of the next `renders` renders take `time`, as a frame that
    /// builds its pipelines does.
    pub fn slow_next_renders(&self, renders: usize, time: Duration) {
        self.script.lock().slow_renders = (renders, time);
    }

    /// Answer the next unanswered render with `answer`.
    pub fn script_render(&self, answer: ScriptedAnswer) {
        self.script.lock().renders.push_back(answer);
    }

    /// Answer the next unanswered attach with `answer`.
    pub fn script_attach(&self, answer: ScriptedAnswer) {
        self.script.lock().attaches.push_back(answer);
    }

    /// Answer the next unanswered resize with `answer`.
    pub fn script_resize(&self, answer: ScriptedAnswer) {
        self.script.lock().resizes.push_back(answer);
    }

    /// Answer the next unanswered restore with `answer`.
    pub fn script_restore(&self, answer: ScriptedAnswer) {
        self.script.lock().restores.push_back(answer);
    }

    /// Answer the next unanswered `apply_textures` with `answer`.
    pub fn script_textures(&self, answer: ScriptedAnswer) {
        self.script.lock().texture_answers.push_back(answer);
    }

    /// Answer the next unanswered `set_debug_overlays` with `answer`.
    pub fn script_debug_overlays(&self, answer: ScriptedAnswer) {
        self.script.lock().debug_overlay_answers.push_back(answer);
    }

    /// Answer the next unanswered `start_snapshot` with `answer` (ADR-0472).
    pub fn script_snapshot(&self, answer: ScriptedSnapshot) {
        self.script.lock().snapshots.push_back(answer);
    }

    /// Complete a pending scripted snapshot for `ticket` with `answer` and
    /// ring its `SnapshotWaker` so an idle executor wakes and delivers it.
    /// Returns `true` if `ticket` was pending.
    #[must_use]
    pub fn complete_pending_snapshot(
        &self,
        ticket: crate::executor::SnapshotTicket,
        answer: crate::executor::SnapshotAnswer,
    ) -> bool {
        let wake = {
            let mut script = self.script.lock();
            let found = script
                .pending_snapshots
                .iter_mut()
                .find(|entry| entry.ticket == ticket)
                .map(|entry| {
                    entry.ready = Some(answer);
                    entry.wake.take()
                });
            drop(script);
            let Some(wake) = found else {
                return false;
            };
            wake
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        true
    }

    /// Number of scripted snapshot maps currently pending.
    #[must_use]
    pub fn pending_snapshot_count(&self) -> usize {
        self.script.lock().pending_snapshots.len()
    }

    /// The texture updates applied so far, oldest first.
    #[must_use]
    pub fn textures(&self) -> Vec<AppliedTextures> {
        self.script.lock().textures.clone()
    }

    /// The explicit memory budgets applied to the backend so far, oldest first.
    #[must_use]
    pub fn memory_budgets(&self) -> Vec<Option<u64>> {
        self.script.lock().memory_budgets.clone()
    }

    /// Lose the device: every render fails
    /// [`Error::DeviceLost`] until a rebuild succeeds.
    pub fn lose_device(&self) {
        self.script.lock().device_lost = true;
    }

    /// Lose the device inside the next render, which fails
    /// [`Error::DeviceLost`], as wgpu's device-lost callback can fire
    /// while a frame records.
    pub fn lose_device_in_next_render(&self) {
        self.script.lock().lose_in_next_render = true;
    }

    /// Panic in the next [`RasterBackend::lose_device`], before the device
    /// is marked lost.
    pub fn panic_in_next_lose_device(&self) {
        self.script.lock().lose_device_panics = true;
    }

    /// Panic in the next [`RasterBackend::tick_not_presented`].
    pub fn panic_in_next_tick_end(&self) {
        self.script.lock().tick_end_panics = true;
    }

    /// Panic in the next [`RasterBackend::take_unwound_fault`], before the
    /// fault is taken.
    pub fn panic_in_next_take_unwound_fault(&self) {
        self.script.lock().take_unwound_fault_panics = true;
    }

    /// Answer `report` from [`RasterBackend::device_report`] while the device
    /// renders, and nothing while it is lost; the executor reads it again
    /// when the device's health moves or another device is installed.
    pub fn report_device(&self, report: Option<crate::device::DeviceReport>) {
        self.script.lock().device_report = report;
    }

    /// Make the owner's next probe for a retried device answer no device,
    /// as when every backend's adapter is still gone after a driver reset. A
    /// host over these slots asks [`Self::probe`] before it probes.
    pub fn refuse_next_probe(&self) {
        self.script.lock().refused_probes += 1;
    }

    /// Count a probe the owner runs for a retried device, and answer
    /// whether it finds a device.
    #[must_use]
    pub fn probe(&self) -> bool {
        let mut script = self.script.lock();
        script.probes += 1;
        let allowed = script.refused_probes == 0;
        if !allowed {
            script.refused_probes -= 1;
        }
        drop(script);
        allowed
    }

    /// The owner's probes for a retried device run so far.
    #[must_use]
    pub fn probes(&self) -> usize {
        self.script.lock().probes
    }

    /// Hand out `gpu` as the GPU time of `slot`'s frame `epoch`, as a GPU
    /// context does once it read the frame's timestamps back (ADR-0388).
    pub fn push_gpu_time(
        &self,
        slot: SlotId,
        epoch: flui_foundation::FrameEpoch,
        gpu: std::time::Duration,
    ) {
        self.script
            .lock()
            .gpu_times
            .push_back((slot, Some(crate::executor::GpuFrameTime::new(epoch, gpu))));
    }

    /// Report `counters` as the raster counters of every frame presented
    /// from now on, or none, as a GPU context does for the frames it draws.
    pub fn report_counters(&self, counters: Option<flui_foundation::RasterCounters>) {
        self.script.lock().counters = counters;
    }

    /// Panic when `slot`'s next GPU time is taken, after the times handed
    /// out before it.
    pub fn panic_taking_gpu_time(&self, slot: SlotId) {
        self.script.lock().gpu_times.push_back((slot, None));
    }

    /// Answer that no device request can be answered where the executor
    /// runs, as the web's context does.
    pub fn disallow_device_requests(&self) {
        self.script.lock().no_device_requests = true;
    }

    /// Answer whether a tick of a slot's tracks has room with `room`, called on
    /// the thread that renders; without one every tick has.
    pub fn answer_tick_room_with(&self, room: impl Fn() -> bool + Send + Sync + 'static) {
        self.script.lock().tick_room = Some(Arc::new(room));
    }

    /// The interval of the ticks each question about their room named, in order.
    #[must_use]
    pub fn tick_asks(&self) -> Vec<std::time::Duration> {
        self.script.lock().tick_asks.clone()
    }

    /// Undo [`disallow_device_requests`](Self::disallow_device_requests): device
    /// requests can be answered where the executor runs again, as a driver
    /// that came back does.
    pub fn allow_device_requests(&self) {
        self.script.lock().no_device_requests = false;
    }

    /// Hold every device request from now on until
    /// [`answer_device_request`](Self::answer_device_request), as a worker
    /// whose driver has not answered yet. Without it a request answers at
    /// once, and the turn that started it installs the device.
    pub fn hold_device_requests(&self) {
        self.script.lock().hold_device_requests = true;
    }

    /// Answer the oldest held device request and call its wake, as its
    /// worker does once the driver answered; the install is answered from
    /// the rebuild script. Answers whether a request was held.
    #[must_use]
    pub fn answer_device_request(&self) -> bool {
        let answered = {
            let mut script = self.script.lock();
            let Some((ticket, answered)) = script.held_requests.pop_front() else {
                return false;
            };
            script.answered_requests.push(ticket);
            answered
        };
        answered.wake();
        true
    }

    /// The device requests still asking.
    #[must_use]
    pub fn held_device_requests(&self) -> usize {
        self.script.lock().held_requests.len()
    }

    /// The device renders again with no device installed, as a backend whose
    /// lost device came back by itself.
    pub fn recover_device(&self) {
        self.script.lock().device_lost = false;
    }

    /// Every device install from now on advances `clock` by `duration`, as an
    /// install that takes the answer late does.
    pub fn set_rebuild_duration(&self, clock: &ManualClock, duration: Duration) {
        self.script.lock().rebuild_takes = Some((clock.clone(), duration));
    }

    /// Answer the next unanswered detach with `answer`: a
    /// [`ScriptedAnswer::Panic`] panics once the slot is forgotten, any
    /// other answer detaches.
    pub fn script_detach(&self, answer: ScriptedAnswer) {
        self.script.lock().detaches.push_back(answer);
    }

    /// Answer the next unanswered reclaim, of either kind (`reclaim` or
    /// `reclaim_transient`), with `answer`: a
    /// [`ScriptedAnswer::Panic`] panics, any other answer frees nothing.
    pub fn script_reclaim(&self, answer: ScriptedAnswer) {
        self.script.lock().reclaims.push_back(answer);
    }

    /// Answer the next unanswered device rebuild with `answer`; one the
    /// script does not answer succeeds. A [`ScriptedAnswer::Panic`] panics
    /// once the new device is in place, so the backend no longer reports the
    /// device lost.
    pub fn script_rebuild(&self, answer: ScriptedAnswer) {
        self.script.lock().rebuilds.push_back(answer);
    }

    /// The next successful rebuild answers that the new device cannot
    /// present to `slot`, for `error`.
    pub fn refuse_on_rebuild(&self, slot: SlotId, error: Error) {
        self.script.lock().rebuild_refusals.push((slot, error));
    }

    /// The configuration each attach so far was given, oldest first.
    #[must_use]
    pub fn attach_configs(&self) -> Vec<(SlotId, SlotConfig)> {
        self.script.lock().attach_configs.clone()
    }

    /// Fragment programs currently registered on this backend, in registration
    /// order.
    #[must_use]
    pub fn registered_programs(&self) -> Vec<crate::ProgramDraws> {
        self.script.lock().registered_programs.clone()
    }

    /// Answer `grant` to every `present_grant` from now on, as a window
    /// slot's surface configured in its mode would.
    pub fn answer_present_grant(&self, grant: Option<flui_foundation::PresentGrant>) {
        self.script.lock().present_grant = grant;
    }

    /// The next presented draws leave glyphs out of their images as `answers` says, oldest first;
    /// each draw after them leaves out none.
    pub fn leave_glyphs_out(&self, answers: impl IntoIterator<Item = bool>) {
        let answers = answers
            .into_iter()
            .map(|left_out| left_out.then_some(RedrawOwed::Glyphs));
        self.script.lock().owes_redraw.extend(answers);
    }

    /// The next presented draws leave `entries` display lists waiting to be tried again after a
    /// panic, one fewer after each draw.
    pub fn leave_entries_waiting(&self, entries: usize) {
        let answers = std::iter::repeat_n(Some(RedrawOwed::Entries), entries);
        self.script.lock().owes_redraw.extend(answers);
    }

    /// The next render leaves a display list out, whose recording panicked with `message`, and
    /// answers what it is scripted to all the same.
    pub fn leave_an_entry_out(&self, message: &'static str) {
        self.script.lock().left_out_panic = Some(message);
    }

    /// The next `owes_redraw` panics.
    pub fn panic_in_next_owes_redraw(&self) {
        self.script.lock().panic_in_owes_redraw = true;
    }

    /// The next `present_grant` panics.
    pub fn panic_in_next_present_grant(&self) {
        self.script.lock().panic_in_present_grant = true;
    }

    /// Leave three asynchronous WebGPU error scopes pending on every presented
    /// `render` while `enabled` is true, until
    /// [`answer_error_scopes`](Self::answer_error_scopes) or
    /// [`answer_one_error_scope`](Self::answer_one_error_scope) resolves them
    /// (ADR-0460 §1).
    pub fn set_async_error_scopes(&self, enabled: bool) {
        self.script.lock().async_error_scopes = enabled;
    }

    /// Resolve all three asynchronous error scopes of `slot`'s oldest
    /// unresolved draw stamped `epoch`, in `scopes` order.
    pub fn answer_error_scopes(
        &self,
        slot: SlotId,
        epoch: flui_foundation::FrameEpoch,
        scopes: [Option<flui_foundation::GpuFault>; 3],
    ) {
        for fault in scopes {
            self.answer_one_error_scope(slot, epoch, fault);
        }
    }

    /// Resolve one asynchronous error scope of `slot`'s oldest unresolved draw
    /// stamped `epoch`.
    pub fn answer_one_error_scope(
        &self,
        slot: SlotId,
        epoch: flui_foundation::FrameEpoch,
        fault: Option<flui_foundation::GpuFault>,
    ) {
        let target = {
            let mut script = self.script.lock();
            let found = script
                .scope_draws
                .iter_mut()
                .find(|(s, e, _, rem, _)| *s == slot && *e == epoch && *rem > 0)
                .map(|(_, _, draw_id, rem, answers)| {
                    *rem -= 1;
                    (*draw_id, Arc::clone(answers))
                });
            while script
                .scope_draws
                .front()
                .is_some_and(|(_, _, _, rem, _)| *rem == 0)
            {
                let _done = script.scope_draws.pop_front();
            }
            drop(script);
            found
        };
        if let Some((draw_id, answers)) = target {
            let captured = fault.map(|fault| crate::device::frame_errors::CapturedFault {
                fault,
                message: format!("scripted asynchronous {fault} error scope"),
            });
            answers.record_answer(draw_id, captured);
        }
    }

    /// How many draws of `slot` still have unresolved asynchronous error scopes
    /// on the current device.
    #[must_use]
    pub fn pending_error_scope_draws(&self, slot: SlotId) -> usize {
        let answers = self
            .script
            .lock()
            .scope_answers
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, answers)| Arc::clone(answers));
        answers.map_or(0, |answers| answers.in_flight_count())
    }

    /// Every call so far, oldest first.
    #[must_use]
    pub fn calls(&self) -> Vec<SlotCall> {
        self.script.lock().calls.clone()
    }

    /// The renders so far.
    #[must_use]
    pub fn renders(&self) -> Vec<(SlotId, DamageRegion)> {
        self.script
            .lock()
            .calls
            .iter()
            .filter_map(|call| match *call {
                SlotCall::Render(slot, damage) => Some((slot, damage)),
                _ => None,
            })
            .collect::<Vec<_>>()
    }

    /// The stamps the frames rendered so far carried to the backend, in
    /// order: what a window slot hands its surface target with each present.
    #[must_use]
    pub fn rendered_frames(&self) -> Vec<flui_foundation::FrameStamp> {
        self.script.lock().rendered_frames.clone()
    }

    /// The time each render so far sampled its scene's tracks at, in order:
    /// [`TrackTime::REST`](flui_layer::TrackTime::REST) for a frame drawn at rest.
    #[must_use]
    pub fn sampled(&self) -> Vec<(SlotId, flui_layer::TrackTime)> {
        self.script.lock().sampled.clone()
    }

    /// Room for `renders` more renders in the script's records, so a test that counts the
    /// heap sees what the executor asks of it and not the records' growth.
    pub fn reserve_renders(&self, renders: usize) {
        let mut script = self.script.lock();
        script.calls.reserve(renders);
        script.rendered_frames.reserve(renders);
        script.sampled.reserve(renders);
    }

    fn answer(&self, call: SlotCall) -> Option<ScriptedAnswer> {
        let mut script = self.script.lock();
        script.calls.push(call);
        match call {
            SlotCall::Attach(..) => script.attaches.pop_front(),
            SlotCall::Render(..) | SlotCall::Immediate(..) => script.renders.pop_front(),
            SlotCall::Textures(_) => script.texture_answers.pop_front(),
            SlotCall::Resize(..) => script.resizes.pop_front(),
            SlotCall::Restore(_) => script.restores.pop_front(),
            SlotCall::Release(_)
            | SlotCall::DisplayColor(..)
            | SlotCall::Subpixels(..)
            | SlotCall::FrameLatency(..)
            | SlotCall::SwapMode(..)
            | SlotCall::NotPresented(..)
            | SlotCall::TickNotPresented(_)
            | SlotCall::LateFault(..)
            | SlotCall::KeepNextImage(_)
            | SlotCall::Snapshot(..) => None,
            SlotCall::DebugOverlays(..) => script.debug_overlay_answers.pop_front(),
            SlotCall::Detach(_) => script.detaches.pop_front(),
            SlotCall::Reclaim(_) | SlotCall::ReclaimTransient => script.reclaims.pop_front(),
            SlotCall::RebuildDevice | SlotCall::AdoptDevice => script.rebuilds.pop_front(),
        }
    }

    /// Succeed, fail or panic as the next scripted answer of `call`'s kind
    /// says.
    fn succeed(&self, call: SlotCall, what: &str) -> Result<()> {
        match self.answer(call) {
            None | Some(ScriptedAnswer::Answer(_)) => Ok(()),
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic | ScriptedAnswer::PanicAfterFault(_)) => {
                panic!("scripted {what} panic")
            }
        }
    }
}

impl RasterBackend for ScriptedSlots {
    fn attach(&mut self, slot: SlotId, target: SlotTarget, config: SlotConfig) -> Result<()> {
        let retired = {
            let mut script = self.script.lock();
            script.attach_configs.push((slot, config));
            let fresh = crate::device::error_scopes::ScopeAnswers::new();
            if let Some((_, existing)) = script.scope_answers.iter_mut().find(|(s, _)| *s == slot) {
                Some(std::mem::replace(existing, fresh))
            } else {
                script.scope_answers.push((slot, fresh));
                None
            }
        };
        if let Some(retired) = retired {
            retired.close();
        }
        let attached = match target {
            SlotTarget::Window(_) => AttachedTarget::Window,
            SlotTarget::Offscreen { size, format } => AttachedTarget::Offscreen(size, format),
        };
        // The surface, if any, drops here, after the script is released.
        self.succeed(SlotCall::Attach(slot, attached), "attach")
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> Result<()> {
        let hold = self.script.lock().resize_hold.take();
        wait_out(hold);
        let result = self.succeed(SlotCall::Resize(slot, size), "resize");
        if result.is_ok() {
            self.script
                .lock()
                .last_presented_stamp
                .retain(|(s, _)| *s != slot);
        }
        result
    }

    fn release(&mut self, slot: SlotId) {
        self.script
            .lock()
            .last_presented_stamp
            .retain(|(s, _)| *s != slot);
        let _none = self.answer(SlotCall::Release(slot));
    }

    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> Result<()> {
        self.script
            .lock()
            .last_presented_stamp
            .retain(|(s, _)| *s != slot);
        let answer = self.succeed(SlotCall::Restore(slot), "restore");
        drop(surface);
        answer
    }

    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> Result<()> {
        let _none = self.answer(SlotCall::DisplayColor(slot, color));
        Ok(())
    }

    fn set_subpixels(&mut self, slot: SlotId, order: Option<SubpixelOrder>) {
        let _none = self.answer(SlotCall::Subpixels(slot, order));
    }

    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency) {
        let _none = self.answer(SlotCall::FrameLatency(slot, latency));
    }

    fn set_swap_mode(&mut self, slot: SlotId, mode: flui_foundation::SwapMode) {
        let _none = self.answer(SlotCall::SwapMode(slot, mode));
    }

    fn set_debug_overlays(
        &mut self,
        slot: SlotId,
        overlays: flui_foundation::DebugOverlays,
    ) -> Result<()> {
        self.succeed(
            SlotCall::DebugOverlays(slot, overlays),
            "set_debug_overlays",
        )
    }

    fn present_grant(&self, _slot: SlotId) -> Option<flui_foundation::PresentGrant> {
        let (grant, panics) = {
            let mut script = self.script.lock();
            (
                script.present_grant,
                std::mem::take(&mut script.panic_in_present_grant),
            )
        };
        assert!(!panics, "injected panic in present_grant");
        grant
    }

    fn owes_redraw(&self, _slot: SlotId) -> Option<RedrawOwed> {
        let (owes, panics) = {
            let mut script = self.script.lock();
            (
                script.owes_redraw.pop_front().flatten(),
                std::mem::take(&mut script.panic_in_owes_redraw),
            )
        };
        assert!(!panics, "injected panic in owes_redraw");
        owes
    }

    fn take_left_out_panic(&mut self, _slot: SlotId) -> Option<CaughtPanic> {
        let message = self.script.lock().left_out_panic.take()?;
        catch(|| std::panic::panic_any(message)).err()
    }

    fn apply_textures(&mut self, slot: SlotId, updates: TextureUpdates) -> Result<()> {
        let applied = AppliedTextures {
            slot,
            frames: updates
                .frames
                .iter()
                .map(|(id, _)| *id)
                .chain(updates.surfaces.iter().map(|(id, _)| *id))
                .collect::<Vec<_>>(),
            retired: updates.retired.clone(),
        };
        self.script.lock().textures.push(applied);
        let answered = self.succeed(SlotCall::Textures(slot), "textures");
        {
            // Kept as a context keeps them, for `kept_textures`: a refused
            // update still applies its retirements and the frames that fit.
            let mut script = self.script.lock();
            script.kept.retain(|(kept_slot, id, _)| {
                *kept_slot != slot
                    || !(updates.retired.contains(id)
                        || updates.frames.iter().any(|(newer, _)| newer == id)
                        || updates.surfaces.iter().any(|(newer, _)| newer == id))
            });
            script.kept.extend(
                updates
                    .frames
                    .iter()
                    .map(|(id, image)| (slot, *id, image.clone())),
            );
        }
        // The images drop here, after the script is released.
        answered
    }

    fn render(
        &mut self,
        slot: SlotId,
        frame: flui_foundation::FrameStamp,
        _scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> Result<PresentOutcome> {
        let hold = self.script.lock().render_hold.take();
        wait_out(hold);
        let takes = self.script.lock().next_render_takes();
        std::thread::sleep(takes);
        {
            let mut script = self.script.lock();
            script.rendered_frames.push(frame);
            script.sampled.push((slot, at));
            if std::mem::take(&mut script.lose_in_next_render) {
                script.device_lost = true;
            }
            if script.device_lost {
                script.calls.push(SlotCall::Render(slot, damage));
                drop(script);
                return Err(Error::DeviceLost);
            }
        }
        let outcome = match self.answer(SlotCall::Render(slot, damage)) {
            None => Ok(PresentOutcome::Presented),
            Some(ScriptedAnswer::Answer(disposition)) => Ok(disposition),
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic) => panic!("scripted render panic"),
            Some(ScriptedAnswer::PanicAfterFault(fault)) => {
                self.script.lock().unwound_fault = Some(fault);
                panic!("scripted render panic after a GPU fault")
            }
        };
        if matches!(outcome, Ok(PresentOutcome::Presented)) {
            let answers = {
                let mut script = self.script.lock();
                if let Some((_, existing)) = script
                    .last_presented_stamp
                    .iter_mut()
                    .find(|(s, _)| *s == slot)
                {
                    *existing = frame;
                } else {
                    script.last_presented_stamp.push((slot, frame));
                }
                script.keep_image_slots.retain(|s| *s != slot);
                if script.async_error_scopes {
                    let answers = if let Some((_, existing)) =
                        script.scope_answers.iter().find(|(s, _)| *s == slot)
                    {
                        Arc::clone(existing)
                    } else {
                        let fresh = crate::device::error_scopes::ScopeAnswers::new();
                        script.scope_answers.push((slot, Arc::clone(&fresh)));
                        fresh
                    };
                    drop(script);
                    Some(answers)
                } else {
                    drop(script);
                    None
                }
            };
            if let Some(answers) = answers
                && let Some(draw_id) = answers.attach_pass(None, frame.epoch)
            {
                let mut script = self.script.lock();
                if script.scope_draws.len() >= 64 {
                    let _evicted = script.scope_draws.pop_front();
                }
                script.scope_draws.push_back((
                    slot,
                    frame.epoch,
                    draw_id,
                    crate::device::error_scopes::SCOPES_PER_PASS,
                    answers,
                ));
            }
        }
        outcome
    }

    fn render_immediate(
        &mut self,
        slot: SlotId,
        _scene: &Scene,
        font_reset: FontReset,
    ) -> Result<PresentOutcome> {
        if self.script.lock().device_lost {
            self.script
                .lock()
                .calls
                .push(SlotCall::Immediate(slot, font_reset));
            return Err(Error::DeviceLost);
        }
        match self.answer(SlotCall::Immediate(slot, font_reset)) {
            None => Ok(PresentOutcome::Presented),
            Some(ScriptedAnswer::Answer(disposition)) => Ok(disposition),
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic) => panic!("scripted lent render panic"),
            Some(ScriptedAnswer::PanicAfterFault(fault)) => {
                self.script.lock().unwound_fault = Some(fault);
                panic!("scripted lent render panic after a GPU fault")
            }
        }
    }

    fn detach(&mut self, slot: SlotId) {
        let answer = self.answer(SlotCall::Detach(slot));
        let retired = {
            let mut script = self.script.lock();
            script.kept.retain(|(kept_slot, _, _)| *kept_slot != slot);
            script.last_presented_stamp.retain(|(s, _)| *s != slot);
            script.pending_snapshots.retain(|entry| entry.slot != slot);
            script.keep_image_slots.retain(|s| *s != slot);
            script
                .scope_answers
                .iter()
                .position(|(s, _)| *s == slot)
                .map(|at| script.scope_answers.swap_remove(at).1)
        };
        if let Some(retired) = retired {
            retired.close();
        }
        assert!(
            !matches!(answer, Some(ScriptedAnswer::Panic)),
            "scripted detach panic"
        );
    }

    fn set_memory_budget(&mut self, budget: Option<u64>) {
        let hold = self.script.lock().budget_hold.take();
        wait_out(hold);
        self.script.lock().memory_budgets.push(budget);
    }

    fn kept_textures(&self, slot: SlotId) -> TextureUpdates {
        TextureUpdates::from_frames(
            self.script
                .lock()
                .kept
                .iter()
                .filter(|(kept_slot, _, _)| *kept_slot == slot)
                .map(|(_, id, image)| (*id, image.clone()))
                .collect::<Vec<_>>(),
        )
    }

    fn reclaim(&mut self, level: MemoryPressureLevel) {
        assert!(
            !matches!(
                self.answer(SlotCall::Reclaim(level)),
                Some(ScriptedAnswer::Panic)
            ),
            "scripted reclaim panic"
        );
    }

    fn reclaim_transient(&mut self) {
        assert!(
            !matches!(
                self.answer(SlotCall::ReclaimTransient),
                Some(ScriptedAnswer::Panic)
            ),
            "scripted transient reclaim panic"
        );
    }

    fn register_fragment_program(&mut self, draws: crate::ProgramDraws) -> Result<()> {
        crate::pipelines::fragment_program::validate_program(draws.program())?;
        let id = draws.program().id();
        let mut script = self.script.lock();
        let others = script
            .registered_programs
            .iter()
            .filter(|held| held.program().id() != id)
            .count();
        if others >= crate::MAX_REGISTERED_PROGRAMS {
            return Err(Error::RegisteredProgramLimit {
                limit: crate::MAX_REGISTERED_PROGRAMS,
            });
        }
        script
            .registered_programs
            .retain(|held| held.program().id() != id);
        script.registered_programs.push(draws);
        drop(script);
        Ok(())
    }

    fn unregister_fragment_program(&mut self, program: &flui_painting::paint::FragmentProgram) {
        self.script
            .lock()
            .registered_programs
            .retain(|held| held.program().id() != program.id());
    }

    fn is_device_lost(&self) -> bool {
        self.script.lock().device_lost
    }

    fn lose_device(&mut self) {
        let mut script = self.script.lock();
        if std::mem::take(&mut script.lose_device_panics) {
            drop(script);
            panic!("scripted lose_device panic");
        }
        script.device_lost = true;
    }

    fn take_unwound_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        let mut script = self.script.lock();
        if std::mem::take(&mut script.take_unwound_fault_panics) {
            drop(script);
            panic!("scripted take_unwound_fault panic");
        }
        script.unwound_fault.take()
    }

    fn device_report(&self) -> Option<crate::device::DeviceReport> {
        let script = self.script.lock();
        if script.device_lost {
            return None;
        }
        script.device_report.clone()
    }

    fn request_device(&mut self, request_id: DeviceRequestId, waker: DeviceWaker) -> Result<()> {
        let mut script = self.script.lock();
        // A request under an earlier ID is dropped, as a context drops
        // its worker's.
        script.held_requests.clear();
        script.answered_requests.clear();
        if script.hold_device_requests {
            script.held_requests.push_back((request_id, waker));
        } else {
            script.answered_requests.push(request_id);
        }
        drop(script);
        Ok(())
    }

    fn install_requested_device(
        &mut self,
        request_id: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>> {
        {
            let mut script = self.script.lock();
            if script
                .held_requests
                .iter()
                .any(|(held, _)| *held == request_id)
            {
                drop(script);
                return None;
            }
            let answered = script.answered_requests.contains(&request_id);
            // Any other answer is one nobody waits for.
            script.held_requests.clear();
            script.answered_requests.clear();
            drop(script);
            if !answered {
                return Some(Err(Error::DeviceRequestRefused {
                    cause: crate::error::DeviceRequestRefusal::NoRequestWaiting,
                }));
            }
        }
        let takes = self.script.lock().rebuild_takes.clone();
        if let Some((clock, took)) = takes {
            clock.advance(took);
        }
        Some(match self.answer(SlotCall::RebuildDevice) {
            None | Some(ScriptedAnswer::Answer(_)) => {
                let (refusals, retired) = {
                    let mut script = self.script.lock();
                    script.device_lost = false;
                    let retired = rotate_scripted_scopes(&mut script.scope_answers);
                    (std::mem::take(&mut script.rebuild_refusals), retired)
                };
                for answers in retired {
                    answers.close();
                }
                Ok(refusals)
            }
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic | ScriptedAnswer::PanicAfterFault(_)) => {
                // The new device is in place when the install unwinds.
                let retired = {
                    let mut script = self.script.lock();
                    script.device_lost = false;
                    rotate_scripted_scopes(&mut script.scope_answers)
                };
                for answers in retired {
                    answers.close();
                }
                panic!("scripted device rebuild panic")
            }
        })
    }

    fn adopt_device(&mut self, device: crate::device::GpuDevice) -> Vec<(SlotId, Error)> {
        drop(device);
        // A scripted panic unwinds before the device is in place: the
        // adoption the owner's retry must answer leaves the device lost.
        assert!(
            !matches!(
                self.answer(SlotCall::AdoptDevice),
                Some(ScriptedAnswer::Panic)
            ),
            "scripted device adoption panic"
        );
        let (refusals, retired) = {
            let mut script = self.script.lock();
            script.device_lost = false;
            let retired = rotate_scripted_scopes(&mut script.scope_answers);
            (std::mem::take(&mut script.rebuild_refusals), retired)
        };
        for answers in retired {
            answers.close();
        }
        refusals
    }

    fn frame_not_presented(&mut self, slot: SlotId, settled: flui_platform::SettledFrames) {
        let _none = self.answer(SlotCall::NotPresented(slot, settled));
    }

    fn tick_has_room(&mut self, _slot: SlotId, interval: std::time::Duration) -> bool {
        let answer = {
            let mut script = self.script.lock();
            script.tick_asks.push(interval);
            script.tick_room.clone()
        };
        answer.is_none_or(|answer| answer())
    }

    fn tick_not_presented(&mut self, slot: SlotId) {
        let _none = self.answer(SlotCall::TickNotPresented(slot));
        let panics = std::mem::take(&mut self.script.lock().tick_end_panics);
        assert!(!panics, "scripted tick_not_presented panic");
    }

    fn can_request_devices(&self) -> bool {
        !self.script.lock().no_device_requests
    }

    fn take_gpu_time(&mut self, slot: SlotId) -> Option<crate::executor::GpuFrameTime> {
        let mut script = self.script.lock();
        let at = script
            .gpu_times
            .iter()
            .position(|(timed, _)| *timed == slot)?;
        let (_, time) = script.gpu_times.remove(at)?;
        drop(script);
        Some(time.unwrap_or_else(|| panic!("scripted GPU time panic")))
    }

    fn take_last_counters(
        &mut self,
        slot: SlotId,
    ) -> Option<crate::frame::protocol::RasterCounters> {
        let _ = slot;
        self.script.lock().counters
    }

    fn set_slot_waker(&mut self, slot: SlotId, waker: SlotFrameWaker) {
        let answers = {
            let mut script = self.script.lock();
            if let Some((_, existing)) = script.scope_answers.iter().find(|(s, _)| *s == slot) {
                Arc::clone(existing)
            } else {
                let fresh = crate::device::error_scopes::ScopeAnswers::new();
                script.scope_answers.push((slot, Arc::clone(&fresh)));
                fresh
            }
        };
        answers.set_waker(waker);
    }

    fn has_pending_frame_errors(&self, slot: SlotId) -> bool {
        let answers = self
            .script
            .lock()
            .scope_answers
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, answers)| Arc::clone(answers));
        answers.is_some_and(|answers| answers.has_pending())
    }

    fn poll_scope_event(&mut self, slot: SlotId) -> Option<ScopeEvent> {
        let answers = self
            .script
            .lock()
            .scope_answers
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, answers)| Arc::clone(answers))?;
        answers.pop_ready()
    }

    fn apply_late_fault(&mut self, slot: SlotId, fault: flui_foundation::GpuFault) {
        let _none = self.answer(SlotCall::LateFault(slot, fault));
        let mut script = self.script.lock();
        script.kept.retain(|(kept_slot, _, _)| *kept_slot != slot);
    }

    fn keep_next_image(&mut self, slot: SlotId) {
        let mut script = self.script.lock();
        script.calls.push(SlotCall::KeepNextImage(slot));
        if !script.keep_image_slots.contains(&slot) {
            script.keep_image_slots.push(slot);
        }
    }

    fn start_snapshot(
        &mut self,
        slot: SlotId,
        ticket: crate::executor::SnapshotTicket,
        region: Option<flui_foundation::geometry::DeviceRect>,
        now: web_time::Instant,
        wake: crate::executor::SnapshotWaker,
    ) -> Option<crate::executor::SnapshotAnswer> {
        let mut script = self.script.lock();
        script.calls.push(SlotCall::Snapshot(slot, ticket, region));
        if script.device_lost {
            return Some(crate::executor::SnapshotAnswer::Refused(
                crate::executor::SnapshotRefusal::DeviceLost,
            ));
        }
        if let Some(scripted) = script.snapshots.pop_front() {
            return match scripted {
                ScriptedSnapshot::Immediate(answer) => Some(answer),
                ScriptedSnapshot::Pending => {
                    script.pending_snapshots.push(PendingScriptedSnapshot {
                        slot,
                        ticket,
                        submitted_at: now,
                        wake: Some(wake),
                        ready: None,
                    });
                    None
                }
                ScriptedSnapshot::DropCallback => {
                    script.pending_snapshots.push(PendingScriptedSnapshot {
                        slot,
                        ticket,
                        submitted_at: now,
                        wake: None,
                        ready: None,
                    });
                    None
                }
            };
        }
        let stamp = script
            .last_presented_stamp
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, stamp)| *stamp);
        drop(script);
        match stamp {
            Some(frame) => Some(crate::executor::SnapshotAnswer::Pixels(
                crate::executor::SnapshotPixels::new(
                    wgpu::TextureFormat::Rgba8Unorm,
                    1,
                    1,
                    vec![255, 255, 255, 255],
                    frame,
                ),
            )),
            None => Some(crate::executor::SnapshotAnswer::Refused(
                crate::executor::SnapshotRefusal::NoImage,
            )),
        }
    }

    fn poll_snapshots(
        &mut self,
        now: web_time::Instant,
        into: &mut Vec<(SlotId, crate::executor::SnapshotOutcome)>,
    ) -> bool {
        let mut script = self.script.lock();
        if script.pending_snapshots.is_empty() {
            return false;
        }
        if script.device_lost {
            for entry in script.pending_snapshots.drain(..) {
                into.push((
                    entry.slot,
                    crate::executor::SnapshotOutcome {
                        ticket: entry.ticket,
                        answer: crate::executor::SnapshotAnswer::Refused(
                            crate::executor::SnapshotRefusal::DeviceLost,
                        ),
                    },
                ));
            }
            return false;
        }
        let mut remaining = Vec::with_capacity(script.pending_snapshots.len());
        for entry in script.pending_snapshots.drain(..) {
            if let Some(answer) = entry.ready {
                into.push((
                    entry.slot,
                    crate::executor::SnapshotOutcome {
                        ticket: entry.ticket,
                        answer,
                    },
                ));
            } else if now.saturating_duration_since(entry.submitted_at)
                >= crate::executor::SNAPSHOT_MAP_DEADLINE
            {
                into.push((
                    entry.slot,
                    crate::executor::SnapshotOutcome {
                        ticket: entry.ticket,
                        answer: crate::executor::SnapshotAnswer::Refused(
                            crate::executor::SnapshotRefusal::TimedOut,
                        ),
                    },
                ));
            } else {
                remaining.push(entry);
            }
        }
        script.pending_snapshots = remaining;
        !script.pending_snapshots.is_empty()
    }

    fn has_pending_snapshots(&self) -> bool {
        !self.script.lock().pending_snapshots.is_empty()
    }
}

fn rotate_scripted_scopes(
    slots: &mut [(SlotId, Arc<crate::device::error_scopes::ScopeAnswers>)],
) -> Vec<Arc<crate::device::error_scopes::ScopeAnswers>> {
    slots
        .iter_mut()
        .map(|(_, answers)| {
            let waker = answers.waker();
            let fresh = crate::device::error_scopes::ScopeAnswers::with_waker(waker);
            std::mem::replace(answers, fresh)
        })
        .collect()
}

/// A surface factory over wgpu's no-op backend, on `display`: its surfaces
/// need neither a GPU nor a window, so a test drives a window slot's commands
/// on [`ScriptedSlots`]. No real adapter presents to them.
///
/// `display` answers the display the factory's targets must be on, as the
/// host's connection does for [`GpuContext::bootstrap`](crate::GpuContext::bootstrap).
#[must_use]
pub fn noop_surface_factory(
    display: std::sync::Arc<dyn flui_platform::DisplayConnection>,
) -> crate::SurfaceFactory {
    crate::SurfaceFactory::new(noop_instance(&display), display)
}

/// What [`GpuContext::probe`](crate::GpuContext::probe) answers, made on
/// wgpu's no-op backend over `display`: a device a test's retry hands the
/// executor, and the factory its windows' next surfaces are made with,
/// without a GPU. The first surface is `None`.
///
/// # Panics
/// Only if the no-op backend gives no adapter or device, which it always gives.
#[must_use]
#[cfg(not(target_arch = "wasm32"))]
pub fn noop_probe(
    display: std::sync::Arc<dyn flui_platform::DisplayConnection>,
) -> crate::device::DeviceProbe {
    let instance = noop_instance(&display);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("the no-op backend has an adapter");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("the no-op backend gives a device");
    crate::device::DeviceProbe {
        factory: crate::SurfaceFactory::new(instance.clone(), display),
        device: crate::device::GpuDevice {
            instance,
            adapter,
            device,
            queue,
            recipe: crate::device::recipe::DeviceRecipe::Offscreen(wgpu::Features::empty()),
        },
        first_surface: None,
    }
}

/// An instance of wgpu's no-op backend alone, on `display`.
pub(crate) fn noop_instance(
    display: &std::sync::Arc<dyn flui_platform::DisplayConnection>,
) -> wgpu::Instance {
    wgpu::Instance::new(crate::device::recipe::instance_descriptor(
        display,
        wgpu::Backends::NOOP,
        wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions {
                enable: true,
                ..Default::default()
            },
            ..Default::default()
        },
    ))
}

/// A platform's wait for the owner thread that stands for Win32's
/// ([`flui_platform::OwnerWait`], ADR-0305 §9): a call queued with
/// [`serve_next_wait`](Self::serve_next_wait) runs inside the owner's next
/// wait, as a message the raster thread sent to the window's thread does,
/// and ends it; otherwise a wait ends when notified or at its timeout.
#[derive(Default)]
pub struct ScriptedOwnerWait {
    state: CrossThreadMutex<OwnerWaitState>,
    notified: CrossThreadCondvar,
}

#[derive(Default)]
struct OwnerWaitState {
    notified: bool,
    served: VecDeque<Box<dyn FnOnce() + Send>>,
    panic_on_notify: bool,
    waits: usize,
    notifications: usize,
}

impl std::fmt::Debug for ScriptedOwnerWait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state.lock();
        f.debug_struct("ScriptedOwnerWait")
            .field("waits", &state.waits)
            .field("notifications", &state.notifications)
            .finish_non_exhaustive()
    }
}

impl ScriptedOwnerWait {
    /// Run `serve` inside the owner's next wait, on the owner's thread.
    pub fn serve_next_wait(&self, serve: impl FnOnce() + Send + 'static) {
        self.state.lock().served.push_back(Box::new(serve));
    }

    /// Panic in the next notification, as a platform's wait that fails.
    pub fn panic_next_notify(&self) {
        self.state.lock().panic_on_notify = true;
    }

    /// How many waits the owner made through it.
    #[must_use]
    pub fn waits(&self) -> usize {
        self.state.lock().waits
    }

    /// How many times the raster thread notified it.
    #[must_use]
    pub fn notifications(&self) -> usize {
        self.state.lock().notifications
    }
}

impl flui_platform::OwnerWait for ScriptedOwnerWait {
    fn notify(&self) {
        let mut state = self.state.lock();
        state.notified = true;
        state.notifications += 1;
        if std::mem::take(&mut state.panic_on_notify) {
            drop(state);
            panic!("scripted owner wait notification panic");
        }
        drop(state);
        self.notified.notify_all();
    }

    fn wait(&self, timeout: Duration) {
        let mut state = self.state.lock();
        state.waits += 1;
        if let Some(serve) = state.served.pop_front() {
            drop(state);
            serve();
            return;
        }
        if !state.notified {
            let _end = self.notified.wait_for(&mut state, timeout);
        }
        state.notified = false;
    }
}

/// The display a test's [`FakeWindow`]s are on: an Xlib display handle
/// without a connection pointer, for [`noop_surface_factory`]. Nothing reads
/// through it; the no-op backend never opens a display.
#[derive(Debug, Default, Clone, Copy)]
pub struct FakeDisplay;

/// An Xlib display handle without a connection pointer.
fn fake_display_handle() -> raw_window_handle::DisplayHandle<'static> {
    let raw = raw_window_handle::RawDisplayHandle::Xlib(raw_window_handle::XlibDisplayHandle::new(
        None, 0,
    ));
    #[expect(
        unsafe_code,
        reason = "test double: a display handle without a pointer"
    )]
    // SAFETY: the handle carries no pointer, so `borrow_raw` has no pointee
    // whose validity it must be promised.
    unsafe {
        raw_window_handle::DisplayHandle::borrow_raw(raw)
    }
}

impl raw_window_handle::HasDisplayHandle for FakeDisplay {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Ok(fake_display_handle())
    }
}

impl flui_platform::DisplayConnection for FakeDisplay {}

/// The display of a host with no window system: it answers no handle, so
/// [`GpuContext::probe`](crate::GpuContext::probe) over it asks each backend
/// for an adapter without a window, on the machine's real GPU.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoDisplay;

impl raw_window_handle::HasDisplayHandle for NoDisplay {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

impl flui_platform::DisplayConnection for NoDisplay {}

/// The report of a device on `backend`, named `adapter`, of `kind`, that
/// lowered `reduced_limits`: what a [`RasterBackend`] a test drives answers
/// from [`RasterBackend::device_report`], since no adapter stands behind it.
#[must_use]
pub fn device_report(
    backend: crate::device::GpuBackend,
    adapter: &str,
    kind: crate::device::AdapterKind,
    reduced_limits: Vec<crate::device::LimitReduction>,
) -> crate::device::DeviceReport {
    crate::device::DeviceReport {
        backend,
        adapter: adapter.to_owned(),
        kind,
        reduced_limits,
    }
}

/// A limit named `limit` the adapter lowered to `granted` from the
/// `wanted` the engine asks for, for a [`device_report`].
#[must_use]
pub fn limit_reduction(
    limit: &'static str,
    wanted: u64,
    granted: u64,
) -> crate::device::LimitReduction {
    crate::device::LimitReduction {
        limit,
        wanted,
        granted,
    }
}

/// A window on [`FakeDisplay`], named by an Xlib window id: a target a
/// [`noop_surface_factory`] makes a surface for, which no real adapter presents
/// to. It records what a renderer tells it: how often it was asked to be kept
/// past its close
/// ([`SurfaceTarget::keep_past_close`](flui_platform::SurfaceTarget::keep_past_close)),
/// each swap chain the surface had
/// ([`SurfaceTarget::swap_chain_notify`](flui_platform::SurfaceTarget::swap_chain_notify)),
/// the frame each pass named when it told the window a present follows
/// ([`SurfaceTarget::pre_present_notify`](flui_platform::SurfaceTarget::pre_present_notify)),
/// when each was about to be seen
/// ([`SurfaceTarget::before_shown`](flui_platform::SurfaceTarget::before_shown)),
/// each frame it was told is on its way to one
/// ([`SurfaceTarget::frame_sent_notify`](flui_platform::SurfaceTarget::frame_sent_notify)),
/// each it was told ended without it, or that none is on its way
/// ([`SurfaceTarget::frames_settled_notify`](flui_platform::SurfaceTarget::frames_settled_notify)),
/// and how long the GPU took for each it was told of
/// ([`SurfaceTarget::frame_gpu_time_notify`](flui_platform::SurfaceTarget::frame_gpu_time_notify)).
#[derive(Debug)]
pub struct FakeWindow {
    id: std::ffi::c_ulong,
    kept_past_close: std::sync::atomic::AtomicUsize,
    frames_sent: CrossThreadMutex<Vec<flui_foundation::FrameStamp>>,
    frames_settled: CrossThreadMutex<Vec<flui_platform::SettledFrames>>,
    gpu_times: CrossThreadMutex<Vec<flui_foundation::GpuFrameTime>>,
    announced: CrossThreadMutex<Vec<AnnouncedPresent>>,
    about_to_show: CrossThreadMutex<Vec<usize>>,
    /// Where the frames are drawn, and whether the last one was as it was about to be shown.
    gpu: CrossThreadMutex<Option<wgpu::Queue>>,
    shown_drawn: std::sync::atomic::AtomicBool,
    swap_chains: CrossThreadMutex<Vec<AnnouncedSwapChain>>,
    pacing: flui_platform::FramePacing,
    /// Whether a tick a renderer draws alone has room.
    ticks: std::sync::atomic::AtomicBool,
    ticks_settled: std::sync::atomic::AtomicUsize,
}

/// A present a renderer announced to a [`FakeWindow`].
#[derive(Debug, Clone, Copy)]
struct AnnouncedPresent {
    frame: Option<flui_foundation::FrameStamp>,
    statistics: flui_platform::SwapChainStatistics,
}

/// A change of its swap chain a renderer announced to a [`FakeWindow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnnouncedSwapChain {
    /// How many presents were announced before it, of the chains before it.
    pub presents_before: usize,
    /// How many presents the new one holds between the application and the
    /// screen; `None` where the surface has none any more.
    pub latency: Option<flui_foundation::FrameLatency>,
    /// The mode its presents are made in; `None` where the surface has none any
    /// more.
    pub mode: Option<flui_foundation::PresentedMode>,
}

impl FakeWindow {
    /// A window with Xlib id `id`, whose display paces its surface.
    #[must_use]
    pub fn new(id: std::ffi::c_ulong) -> Self {
        Self {
            id,
            kept_past_close: std::sync::atomic::AtomicUsize::new(0),
            frames_sent: CrossThreadMutex::default(),
            frames_settled: CrossThreadMutex::default(),
            gpu_times: CrossThreadMutex::default(),
            announced: CrossThreadMutex::new(Vec::new()),
            about_to_show: CrossThreadMutex::default(),
            gpu: CrossThreadMutex::default(),
            shown_drawn: std::sync::atomic::AtomicBool::new(false),
            swap_chains: CrossThreadMutex::new(Vec::new()),
            pacing: flui_platform::FramePacing::Display,
            ticks: std::sync::atomic::AtomicBool::new(true),
            ticks_settled: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Answer a renderer from now on that a tick it draws alone has `room`, or
    /// none; it has some until told.
    pub fn answer_ticks(&self, room: bool) {
        self.ticks.store(room, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many ticks the window was told ended without a present.
    #[must_use]
    pub fn ticks_settled(&self) -> usize {
        self.ticks_settled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A window with Xlib id `id` whose compositor paces its surface, as a
    /// Wayland window's does.
    #[must_use]
    pub fn compositor_paced(id: std::ffi::c_ulong) -> Self {
        Self {
            pacing: flui_platform::FramePacing::Compositor,
            ..Self::new(id)
        }
    }

    /// The frames the window was told are on their way to a present another
    /// thread makes, in order.
    #[must_use]
    pub fn frames_sent(&self) -> Vec<flui_foundation::FrameStamp> {
        self.frames_sent.lock().clone()
    }

    /// What the window was told of frames that ended without a present, in order.
    #[must_use]
    pub fn frames_settled(&self) -> Vec<flui_platform::SettledFrames> {
        self.frames_settled.lock().clone()
    }

    /// How long the GPU took for each frame the window was told of, in order.
    #[must_use]
    pub fn gpu_times(&self) -> Vec<flui_foundation::GpuFrameTime> {
        self.gpu_times.lock().clone()
    }

    /// How many times the host asked to keep this window past its close.
    #[must_use]
    pub fn kept_past_close(&self) -> usize {
        self.kept_past_close
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The presents a renderer announced to this window, in order: the frame
    /// each named (`None` for a scene lent outside the frames), one for each
    /// pass that reached its present.
    #[must_use]
    pub fn announced_presents(&self) -> Vec<Option<flui_foundation::FrameStamp>> {
        self.announced
            .lock()
            .iter()
            .map(|present| present.frame)
            .collect()
    }

    /// Each time a renderer told this window that a frame is about to be seen: how
    /// many presents were announced before.
    #[must_use]
    pub fn about_to_show(&self) -> Vec<usize> {
        self.about_to_show.lock().clone()
    }

    /// The frames of this window are drawn on `queue`, for [`Self::was_shown_drawn`].
    #[cfg(test)]
    pub(crate) fn draws_on(&self, queue: &wgpu::Queue) {
        *self.gpu.lock() = Some(queue.clone());
    }

    /// Whether the GPU was done with the last frame once the window had it finished, right
    /// before it was seen.
    #[cfg(test)]
    pub(crate) fn was_shown_drawn(&self) -> bool {
        self.shown_drawn.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The changes of its swap chain a renderer announced to this window, in order.
    #[must_use]
    pub fn announced_swap_chains(&self) -> Vec<AnnouncedSwapChain> {
        self.swap_chains.lock().clone()
    }

    /// What the renderer said of its swap chain with each of those presents,
    /// in the same order.
    #[must_use]
    pub fn announced_statistics(&self) -> Vec<flui_platform::SwapChainStatistics> {
        self.announced
            .lock()
            .iter()
            .map(|present| present.statistics)
            .collect()
    }
}

impl raw_window_handle::HasWindowHandle for FakeWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let raw = raw_window_handle::RawWindowHandle::Xlib(
            raw_window_handle::XlibWindowHandle::new(self.id),
        );
        // SAFETY: an Xlib window handle is an integer id, not a pointer, so
        // `borrow_raw` has no pointee whose validity it must be promised.
        #[expect(unsafe_code, reason = "test double: a window handle without a pointer")]
        let handle = unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) };
        Ok(handle)
    }
}

impl raw_window_handle::HasDisplayHandle for FakeWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Ok(fake_display_handle())
    }
}

impl flui_platform::SurfaceTarget for FakeWindow {
    fn pre_present_notify(
        &self,
        frame: Option<flui_foundation::FrameStamp>,
        statistics: flui_platform::SwapChainStatistics,
    ) {
        self.announced
            .lock()
            .push(AnnouncedPresent { frame, statistics });
    }

    fn before_shown(&self, finish: &dyn Fn()) {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

        // Only a test that asks has the frame finished first: a host whose window is not being
        // resized leaves it to the GPU.
        let queue = self.gpu.lock().clone();
        if let Some(queue) = queue {
            let drawn = std::sync::Arc::new(AtomicBool::new(false));
            let done = std::sync::Arc::clone(&drawn);
            queue.on_submitted_work_done(move || done.store(true, SeqCst));
            finish();
            self.shown_drawn.store(drawn.load(SeqCst), SeqCst);
        }
        let presents = self.announced.lock().len();
        self.about_to_show.lock().push(presents);
    }

    fn swap_chain_notify(&self, chain: Option<flui_platform::NewSwapChain>) {
        let presents_before = self.announced.lock().len();
        self.swap_chains.lock().push(AnnouncedSwapChain {
            presents_before,
            latency: chain.as_ref().map(|chain| chain.latency),
            mode: chain.map(|chain| chain.mode),
        });
    }

    fn frame_pacing(&self) -> flui_platform::FramePacing {
        self.pacing
    }

    fn keep_past_close(&self) {
        self.kept_past_close
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn frame_sent_notify(&self, frame: flui_foundation::FrameStamp) {
        self.frames_sent.lock().push(frame);
    }

    fn frames_settled_notify(&self, settled: flui_platform::SettledFrames) {
        self.frames_settled.lock().push(settled);
    }

    fn frame_gpu_time_notify(&self, time: flui_foundation::GpuFrameTime) {
        self.gpu_times.lock().push(time);
    }

    fn tick_has_room(&self, _interval: std::time::Duration) -> bool {
        self.ticks.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn tick_settled_notify(&self) {
        self.ticks_settled
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
pub(crate) use crate::surface::scripted::ScriptedConfigure;
pub use crate::surface::scripted::{AcquireScript, ScriptedAcquire};

/// A real `WindowSlot` attached to a
/// [`HeadlessRenderer`](crate::HeadlessRenderer)'s GPU context with scripted
/// swapchain acquisition, so integration and golden tests exercise the exact
/// window-slot frame protocol, damage planning, post-timestamp debug overlays
/// and `present_with_damage` rects without an OS window.
pub struct ScriptedWindowSlot<'a> {
    renderer: &'a crate::HeadlessRenderer,
    slot: SlotId,
    size: (u32, u32),
    next_epoch: u64,
}

/// What a pass with tessellated edges draws at four samples (ADR-0482), for
/// [`ScriptedWindowSlot::pin_edges`].
#[expect(
    clippy::exhaustive_enums,
    reason = "the shapes a bench compares, matched whole by it"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinnedEdges {
    /// The rects that hold its edges or its whole target, whichever the
    /// engine predicts cheaper.
    Cheaper,
    /// Its whole target.
    Whole,
    /// The rects that hold its edges.
    Rects,
}

impl std::fmt::Debug for ScriptedWindowSlot<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedWindowSlot")
            .field("slot", &self.slot)
            .field("size", &self.size)
            .field("next_epoch", &self.next_epoch)
            .finish_non_exhaustive()
    }
}

impl<'a> ScriptedWindowSlot<'a> {
    /// An 8-bit `Rgba8Unorm` sRGB window slot at `size` device pixels.
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid or `renderer` is busy.
    pub fn srgb8(renderer: &'a crate::HeadlessRenderer, size: (u32, u32)) -> Result<Self> {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let offer = Arc::new(crate::surface::slot::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Srgb8,
                display: None,
            },
            offer,
        )
    }

    /// A hardware-sRGB (`Bgra8UnormSrgb`) window slot whose presented format
    /// differs from the painter's `Rgba8Unorm` working format and uses linear
    /// presentation output encoding.
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid or `renderer` is busy.
    pub fn non_working_srgb(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
    ) -> Result<Self> {
        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        let offer = Arc::new(crate::surface::slot::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Srgb8,
                display: None,
            },
            offer,
        )
    }

    /// An HDR `Rgba16Float` (`ExtendedSrgbLinear`) window slot with `headroom`
    /// over SDR white (`headroom > 1.0`).
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid, `headroom` is not valid HDR
    /// headroom, or `renderer` is busy.
    pub fn hdr_rgba16f(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
        headroom: f32,
    ) -> Result<Self> {
        let sdr = wgpu::TextureFormat::Rgba8Unorm;
        let hdr_fmt = wgpu::TextureFormat::Rgba16Float;
        let offer = Arc::new(crate::surface::slot::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![hdr_fmt, sdr],
                format_capabilities: vec![
                    wgpu::SurfaceFormatCapabilities {
                        format: hdr_fmt,
                        color_spaces: wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
                    },
                    wgpu::SurfaceFormatCapabilities {
                        format: sdr,
                        color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                    },
                ],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        let head =
            flui_platform::Headroom::try_new(headroom).map_err(|_| Error::InvalidRenderTarget {
                reason: "scripted HDR headroom must be finite and above 1.0",
            })?;
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Hdr,
                display: Some(flui_platform::DisplayColor::High(
                    flui_platform::ColorGamut::Srgb,
                    Ok(head),
                )),
            },
            offer,
        )
    }

    /// An HDR10 `Rgb10a2Unorm` (`Bt2100Pq`) window slot with `headroom` over
    /// SDR white (`headroom > 1.0`).
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid, `headroom` is not valid HDR
    /// headroom, or `renderer` is busy.
    pub fn hdr_pq10(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
        headroom: f32,
    ) -> Result<Self> {
        let sdr = wgpu::TextureFormat::Rgba8Unorm;
        let pq_fmt = wgpu::TextureFormat::Rgb10a2Unorm;
        let offer = Arc::new(crate::surface::slot::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![pq_fmt, sdr],
                format_capabilities: vec![
                    wgpu::SurfaceFormatCapabilities {
                        format: pq_fmt,
                        color_spaces: wgpu::SurfaceColorSpaces::BT2100_PQ,
                    },
                    wgpu::SurfaceFormatCapabilities {
                        format: sdr,
                        color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                    },
                ],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        let head =
            flui_platform::Headroom::try_new(headroom).map_err(|_| Error::InvalidRenderTarget {
                reason: "scripted HDR headroom must be finite and above 1.0",
            })?;
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Hdr,
                display: Some(flui_platform::DisplayColor::High(
                    flui_platform::ColorGamut::DisplayP3,
                    Ok(head),
                )),
            },
            offer,
        )
    }

    fn attach_with_offer(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
        request: crate::surface::color::ColorRequest,
        offer: Arc<crate::surface::slot::SurfaceOffer>,
    ) -> Result<Self> {
        let factory = noop_surface_factory(Arc::new(FakeDisplay));
        let surface = factory.create(Arc::new(FakeWindow::new(1)))?;
        let slot = renderer.with_testing_context(|context, mint| {
            let max = context.max_texture_dimension();
            if size.0 == 0 || size.1 == 0 || size.0 > max || size.1 > max {
                return Err(Error::InvalidTargetSize {
                    width: size.0,
                    height: size.1,
                });
            }
            let slot = mint.mint()?;
            let window = crate::surface::slot::WindowSlot::scripted_with_offer(
                surface,
                size,
                request,
                offer,
                ScriptedAcquire::Success,
            )?;
            context.insert_scripted_window(slot, window)?;
            Ok(slot)
        })?;
        Ok(Self {
            renderer,
            slot,
            size,
            next_epoch: 1,
        })
    }

    /// Configures `overlays` on this window slot through [`RasterBackend::set_debug_overlays`].
    ///
    /// # Errors
    /// Returns [`Error`] if `renderer` is busy or the slot is detached.
    pub fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) -> Result<()> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| context.set_debug_overlays(slot, overlays))
    }

    /// Replaces the scripted swapchain acquisition answers.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn set_acquire_script(&mut self, script: impl Into<AcquireScript>) {
        let slot = self.slot;
        let script = script.into();
        self.renderer
            .with_testing_context(|context, _| {
                if let Some(window) = context.scripted_window_mut(slot) {
                    window.set_acquire_script(script);
                }
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Redraws every damage region one pass per rect while `pinned`, whatever
    /// the planner predicts, and as the planner chooses otherwise.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn pin_region_to_rects(&mut self, pinned: bool) {
        let slot = self.slot;
        let shape = pinned.then_some(crate::frame::region_cost::RegionShape::Rects);
        self.renderer
            .with_testing_context(|context, _| {
                if let Some(window) = context.scripted_window_mut(slot) {
                    window.pin_region_shape(shape);
                }
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Draws every pass with tessellated edges in `shape` from now on. The
    /// first frame makes the painter this pins, so a call before it is lost.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn pin_edges(&mut self, shape: PinnedEdges) {
        use crate::replay::edge_rects::EdgeShape;
        let shape = match shape {
            PinnedEdges::Cheaper => EdgeShape::Cheaper,
            PinnedEdges::Whole => EdgeShape::Whole,
            PinnedEdges::Rects => EdgeShape::Rects,
        };
        self.renderer
            .with_testing_context(|context, _| {
                context.pin_edge_shape(shape);
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Arms a one-shot pipeline failure on the next debug-overlay draw.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn refuse_next_overlay_pipeline(&mut self) {
        self.renderer
            .with_testing_context(|context, _| {
                context.refuse_next_overlay_pipeline();
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Whether an unchanged scene would render on the next frame (instead of
    /// skipping before acquisition).
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn needs_frame(&self) -> bool {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| {
                Ok(context
                    .scripted_window_mut(slot)
                    .is_some_and(|window| window.needs_frame()))
            })
            .expect("scripted window slot is idle")
    }

    /// Renders one frame of `scene` with `damage` into this window slot.
    ///
    /// # Errors
    /// Forwards any frame or acquisition [`Error`].
    pub fn render(&mut self, scene: &Scene, damage: DamageRegion) -> Result<PresentOutcome> {
        let slot = self.slot;
        let epoch = flui_foundation::FrameEpoch::from_raw(self.next_epoch);
        self.next_epoch = self.next_epoch.saturating_add(1);
        let stamp = flui_foundation::FrameStamp::new(
            flui_foundation::PresentationAddress {
                ui_runtime_id: flui_foundation::UiRuntimeId::new(1),
                presentation_id: flui_foundation::PresentationId::new(1),
            },
            epoch,
            flui_foundation::SurfaceGeneration::ZERO.next(),
        );
        self.renderer.with_testing_context(|context, _| {
            let outcome =
                context.render(slot, stamp, scene, damage, flui_layer::TrackTime::REST)?;
            context.collect_slot_timestamps(slot);
            Ok(outcome)
        })
    }

    /// Drains the `present_with_damage` rect lists handed to each present since
    /// the last call (an empty inner `Vec` denotes full-surface damage).
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_presented_damage(&mut self) -> Vec<Vec<wgpu::Rect<u32>>> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| {
                Ok(context
                    .scripted_window_mut(slot)
                    .map_or_else(Vec::new, |window| {
                        window
                            .take_presented_damage()
                            .into_iter()
                            .map(|damage| damage.rects().to_vec())
                            .collect()
                    }))
            })
            .expect("scripted window slot is idle")
    }

    /// Takes the [`RasterCounters`](crate::frame::protocol::RasterCounters) of
    /// the last frame rendered on this slot.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_last_counters(&mut self) -> Option<flui_foundation::RasterCounters> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| Ok(context.take_last_counters(slot)))
            .expect("scripted window slot is idle")
    }

    /// Takes the oldest unread [`GpuFrameTime`](crate::executor::GpuFrameTime)
    /// recorded on this slot's timestamp ring.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_gpu_time(&mut self) -> Option<crate::executor::GpuFrameTime> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| {
                context.collect_slot_timestamps(slot);
                Ok(context.take_gpu_time(slot))
            })
            .expect("scripted window slot is idle")
    }

    /// Takes the pass scopes read back under the current arm on this slot.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_pass_times(&mut self) -> Vec<PassTime> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| Ok(context.take_pass_times(slot).1))
            .expect("scripted window slot is idle")
    }

    /// Reads back the 4-byte-per-pixel bytes of the last presented swapchain
    /// texture (RGBA8 on `Rgba8Unorm`, BGRA8 on `Bgra8UnormSrgb`).
    ///
    /// # Errors
    /// Returns [`Error`] if no frame has presented yet or readback fails.
    pub fn read_presented_bytes(&self) -> Result<Vec<u8>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let texture = context
                .scripted_window_mut(slot)
                .and_then(|window| window.last_presented().cloned())
                .ok_or(Error::InvalidRenderTarget {
                    reason: "no presented texture is available on the scripted window slot",
                })?;
            crate::device::readback::readback_rgba(&domain, &texture, width, height)
        })
    }

    /// Reads back the `Rgba16Float` pixels of the last presented swapchain
    /// texture as `[r, g, b, a]` `f32` values.
    ///
    /// # Errors
    /// Returns [`Error`] if no frame has presented yet or readback fails.
    pub fn read_presented_rgba16f(&self) -> Result<Vec<[f32; 4]>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let texture = context
                .scripted_window_mut(slot)
                .and_then(|window| window.last_presented().cloned())
                .ok_or(Error::InvalidRenderTarget {
                    reason: "no presented texture is available on the scripted window slot",
                })?;
            let raw =
                crate::device::readback::readback_texels(&domain, &texture, width, height, 8)?;
            Ok(decode_rgba16f_bytes(&raw))
        })
    }

    /// Reads back the 4-byte-per-pixel RGBA8 bytes of the slot's committed
    /// `RetainedTarget`, or `None` when no retained target is allocated.
    ///
    /// # Errors
    /// Returns [`Error`] if readback fails.
    pub fn read_retained_rgba(&self) -> Result<Option<Vec<u8>>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let Some(texture) = context
                .scripted_window_mut(slot)
                .and_then(|window| window.retained_texture().cloned())
            else {
                return Ok(None);
            };
            crate::device::readback::readback_rgba(&domain, &texture, width, height).map(Some)
        })
    }

    /// Reads back the `Rgba16Float` pixels of the slot's committed
    /// `RetainedTarget`, or `None` when no retained target is allocated.
    ///
    /// # Errors
    /// Returns [`Error`] if readback fails.
    pub fn read_retained_rgba16f(&self) -> Result<Option<Vec<[f32; 4]>>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let Some(texture) = context
                .scripted_window_mut(slot)
                .and_then(|window| window.retained_texture().cloned())
            else {
                return Ok(None);
            };
            let raw =
                crate::device::readback::readback_texels(&domain, &texture, width, height, 8)?;
            Ok(Some(decode_rgba16f_bytes(&raw)))
        })
    }
}

impl Drop for ScriptedWindowSlot<'_> {
    fn drop(&mut self) {
        let slot = self.slot;
        let _ = self.renderer.with_testing_context(|context, _| {
            let _ = context.detach(slot);
            Ok(())
        });
    }
}

fn decode_rgba16f_bytes(raw: &[u8]) -> Vec<[f32; 4]> {
    let mut out = Vec::with_capacity(raw.len() / 8);
    for px in raw.as_chunks::<8>().0 {
        out.push([
            flui_foundation::half_float::decode(u16::from_le_bytes([px[0], px[1]])),
            flui_foundation::half_float::decode(u16::from_le_bytes([px[2], px[3]])),
            flui_foundation::half_float::decode(u16::from_le_bytes([px[4], px[5]])),
            flui_foundation::half_float::decode(u16::from_le_bytes([px[6], px[7]])),
        ]);
    }
    out
}

/// The calls wgpu refused on a domain's device, as the text of each error,
/// read from the log of the record the domain's handler writes
/// (`device::frame_errors`): the handler stays the domain's, so a frame's
/// window still sees the errors its work raises. wgpu validates every call
/// over its no-op backend, which executes none, so a test of a frame on that
/// backend reads here whether the frame's passes, pipelines and bindings fit
/// the textures they were given.
#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct RefusedCalls(Arc<crate::device::frame_errors::FrameErrors>);

#[cfg(test)]
impl RefusedCalls {
    /// Keep what wgpu refuses on `domain`'s device from here on.
    pub(crate) fn of(domain: &crate::device::domain::DeviceDomain) -> Self {
        let errors = Arc::clone(domain.frame_errors());
        let _earlier = errors.take_log();
        Self(errors)
    }

    /// What was refused since the last call, in order.
    pub(crate) fn take(&self) -> Vec<String> {
        self.0.take_log()
    }
}

/// A surface whose acquisitions answer from a script, in order, and which
/// logs each call the acquire path makes on it: how the escalation of
/// [`acquire_surface_texture_with`](crate::surface::present::acquire_surface_texture_with)
/// is read without a GPU surface.
#[cfg(test)]
pub(crate) struct ScriptedSurface {
    outcomes: std::vec::IntoIter<crate::surface::present::SurfaceAcquireOutcome<u8>>,
    /// The calls made on the surface since a test last cleared them.
    pub(crate) calls: Vec<&'static str>,
}

#[cfg(test)]
impl ScriptedSurface {
    /// A surface whose acquisitions answer `outcomes`, in order.
    pub(crate) fn new(outcomes: Vec<crate::surface::present::SurfaceAcquireOutcome<u8>>) -> Self {
        Self {
            outcomes: outcomes.into_iter(),
            calls: Vec::new(),
        }
    }

    /// Whether every scripted answer was asked for.
    pub(crate) fn is_spent(&self) -> bool {
        self.outcomes.as_slice().is_empty()
    }
}

#[cfg(test)]
impl crate::surface::present::SurfaceAcquireBackend for ScriptedSurface {
    type Frame = u8;

    fn acquire(&mut self) -> crate::surface::present::SurfaceAcquireOutcome<Self::Frame> {
        self.calls.push("acquire");
        self.outcomes
            .next()
            .expect("BUG: the case scripts every acquisition it makes")
    }

    fn reconfigure(&mut self) {
        self.calls.push("reconfigure");
    }
}
