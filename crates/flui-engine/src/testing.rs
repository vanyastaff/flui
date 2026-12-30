//! Test and benchmark support for code that drives the raster executor without
//! a GPU (ADR-0243: the fake sits beside its contract, [`RasterBackend`](crate::executor::RasterBackend)), plus
//! internal renderer types re-exported strictly for benches and allocation tests.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};

use crate::error::Result;

pub use crate::blit::SurfaceBlitter;
pub use crate::device::encoder::FrameEncoder;
pub use crate::painter::FramePainter;
pub use crate::record::path_cache::{PathCache, TessellationKey};
pub use crate::resources::external_textures::{
    ExternalAlpha, ExternalColorEncoding, ExternalSampling, ExternalTextureDescriptor,
    ExternalTextureEntry, ExternalTextureRegistry,
};
pub use flui_foundation::GpuPassTime;

#[cfg(test)]
pub(crate) use crate::surface::scripted::ScriptedConfigure;
pub use crate::surface::scripted::{AcquireScript, ScriptedAcquire};

mod scripted_slots;
#[cfg(not(target_arch = "wasm32"))]
mod window_renderer;
mod windows;

pub use scripted_slots::{
    AppliedTextures, AttachedTarget, CallHold, HeldProbe, ProbeScript, ScriptedAnswer,
    ScriptedProbe, ScriptedSlots, ScriptedSnapshot, SlotCall,
};
#[cfg(not(target_arch = "wasm32"))]
pub use window_renderer::{WindowRenderer, WindowRenderers};
pub use windows::{
    AnnouncedSwapChain, FakeWindow, PinnedEdges, ScriptedWindowSlot, ToldOfNativeViews,
};
#[cfg(test)]
pub(crate) use windows::{RefusedCalls, ScriptedSurface};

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
/// filters, and the contents a segment shows together), compiles them, materializes the aliased slots and releases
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
    )
    .expect("a visible shadow has a tile");

    let mut step = || {
        let mut builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192);
        let target = builder.import_attachment("target");
        let input = builder.filter_input((128, 128));
        let _ = builder.lone_shadow(tile, attachment, input.texture());
        let _ = builder.filter_chain(input, &passes, &steps, target);
        let content = builder.filter_input((96, 96));
        let _ = builder.layer_chain(content, &layer_filters, (96, 96), target);
        let shown = [(); 24].map(|()| builder.filter_input((32, 32)).texture());
        builder.read_together(&shown, target);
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
    )
    .expect("a visible shadow has a tile");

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
                let _ = builder.lone_shadow(tile, attachment, input.texture());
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
/// [`Error::FrameAlreadyActive`](crate::Error::FrameAlreadyActive) if a capture is active.
pub fn arm_pass_scopes(renderer: &crate::HeadlessRenderer, armed: bool) -> crate::Result<()> {
    renderer.arm_pass_scopes(armed)
}

/// The pass times of `renderer`'s last capture read back under the current
/// arm, in the order the passes ran; none while disarmed or on a device
/// without timestamp queries.
///
/// # Errors
/// [`Error::FrameAlreadyActive`](crate::Error::FrameAlreadyActive) if a capture is active.
pub fn take_pass_times(renderer: &crate::HeadlessRenderer) -> crate::Result<Vec<GpuPassTime>> {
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
/// Returns [`Error`](crate::Error) when no GPU adapter or device is available.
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
        crate::device::recipe::DeviceRecipe::offscreen(wgpu::Features::empty()),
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
            recipe: crate::device::recipe::DeviceRecipe::offscreen(wgpu::Features::empty()),
        },
        first_surface: None,
    }
}

/// The no-op device of [`noop_probe`] as a probe's driver step answers it on a
/// worker: a script's answer for [`ProbeWorker::scripted`](crate::device::ProbeWorker::scripted).
#[must_use]
#[cfg(not(target_arch = "wasm32"))]
pub fn noop_driver_device(
    display: std::sync::Arc<dyn flui_platform::DisplayConnection>,
) -> crate::device::DriverAnswer {
    let device = noop_probe(std::sync::Arc::clone(&display)).device;
    crate::device::DriverAnswer::Device(crate::device::ProbedDevice::new(device, display))
}

/// A backend's adapters as a probe's driver step lists them, from the no-op
/// backend: it makes a surface over any window of `display` and presents to
/// none, so the owner's step refuses it and the probe has no backend left.
#[must_use]
#[cfg(not(target_arch = "wasm32"))]
pub fn noop_driver_adapters(
    display: std::sync::Arc<dyn flui_platform::DisplayConnection>,
) -> crate::device::DriverAnswer {
    let instance = noop_instance(&display);
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    crate::device::DriverAnswer::Adapters(crate::device::SurfaceStep::listed(
        display, instance, adapters,
    ))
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
#[expect(
    clippy::exhaustive_structs,
    reason = "the name of a display, with no state"
)]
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
#[expect(
    clippy::exhaustive_structs,
    reason = "the name of a display, with no state"
)]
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
/// lowered `reduced_limits`: what a [`RasterBackend`](crate::executor::RasterBackend) a test drives answers
/// from [`RasterBackend::device_report`](crate::executor::RasterBackend::device_report), since no adapter stands behind it.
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
