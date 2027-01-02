//! A context on a device an application made (ADR-0554 §6): whose an error
//! is, how a loss is found, and that the device's handlers stay the
//! application's.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_foundation::{GpuFault, geometry::Rect, panic::FirstPanic};
use flui_layer::{Scene, SceneBuilder};
use flui_painting::{Canvas, paint::Paint, styling::Color};

use super::GpuContext;
use crate::{
    device::{
        DeviceWatch, HostDevice,
        encode_worker::{EncodeWorker, SideRecording},
        encoder::FrameEncoder,
    },
    error::{DeviceRequestRefusal, Error, Result},
    executor::{RasterBackend, SlotId, SlotMint},
    tests::support::refused_allocation,
};

const SIDE: u32 = 16;

fn filled(color: Color) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(color),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A device of the application's own, on no hardware: wgpu checks and
/// refuses calls on it as on any other.
#[derive(Clone)]
struct NoopDevice {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl NoopDevice {
    fn new() -> Self {
        Self::with_limits(wgpu::Limits::default())
    }

    fn with_limits(required_limits: wgpu::Limits) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions::enabled(),
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the no-op adapter");
        Self::on(instance, adapter, required_limits)
    }

    fn on(instance: wgpu::Instance, adapter: wgpu::Adapter, required_limits: wgpu::Limits) -> Self {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits,
            ..Default::default()
        }))
        .expect("the application's device");
        Self {
            instance,
            adapter,
            device,
            queue,
        }
    }

    fn lent(&self, watch: &DeviceWatch) -> HostDevice {
        HostDevice::new(
            self.instance.clone(),
            self.adapter.clone(),
            self.device.clone(),
            self.queue.clone(),
            watch.clone(),
        )
    }

    /// The device's loss, told to its callback from inside the poll.
    fn lose(&self) {
        self.device.destroy();
        let _polled = self.device.poll(wgpu::PollType::Poll);
    }
}

/// What the application's own handlers heard.
#[derive(Clone, Default)]
struct Application {
    errors: Arc<AtomicUsize>,
    losses: Arc<AtomicUsize>,
}

impl Application {
    /// Its handlers, installed through a watch.
    fn installs(&self, device: &wgpu::Device) -> DeviceWatch {
        let (errors, losses) = (Arc::clone(&self.errors), Arc::clone(&self.losses));
        DeviceWatch::install(
            device,
            move |_error| {
                errors.fetch_add(1, Ordering::SeqCst);
            },
            move |_reason, _message| {
                losses.fetch_add(1, Ordering::SeqCst);
            },
        )
    }

    /// A handler that hears every error of `device` and tells the engine
    /// nothing.
    fn keeps_to_itself(&self, device: &wgpu::Device) {
        let errors = Arc::clone(&self.errors);
        device.on_uncaptured_error(Arc::new(move |_error: wgpu::Error| {
            errors.fetch_add(1, Ordering::SeqCst);
        }));
    }

    fn errors(&self) -> usize {
        self.errors.load(Ordering::SeqCst)
    }

    fn losses(&self) -> usize {
        self.losses.load(Ordering::SeqCst)
    }
}

/// A context on `host` with one slot, and the slot.
fn drawn_on(host: HostDevice) -> (GpuContext, SlotId) {
    let mut context = GpuContext::try_on_host_device(host).expect("the engine can draw on it");
    let slot = SlotMint::default().mint().expect("a slot");
    context
        .attach_offscreen(slot, (SIDE, SIDE), wgpu::TextureFormat::Rgba8Unorm)
        .expect("attached");
    (context, slot)
}

fn draw(context: &mut GpuContext, slot: SlotId) -> Result<()> {
    context.render_slot(slot, &filled(Color::GREEN), flui_layer::TrackTime::REST)
}

fn fault_of(drawn: &Result<()>) -> Option<GpuFault> {
    match drawn {
        Err(Error::Gpu { fault, .. }) => Some(*fault),
        _ => None,
    }
}

/// An error the application raises between two frames is its own: its
/// handler hears it, and the frames around it are drawn.
///
/// Red-check: answer `true` from `DeviceWatch::takes` for a thread that
/// carries no mark, and the application hears nothing; leave the mark of
/// `EngineCall` in place on drop, and it hears the first error alone.
/// ```diff
/// src/device/watch.rs
///          let Ok(Some(errors)) = errors else {
/// -            return false;
/// +            return true;
/// ```
/// ```diff
/// src/device/watch.rs
/// -            drop(CALLING.replace(before));
/// +            drop(before);
/// ```
#[test]
fn an_error_of_the_application_is_not_a_frames_fault() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);

    refused_allocation(&noop_device.device);
    assert_eq!(application.errors(), 1, "before the engine is there");

    let (mut context, slot) = drawn_on(noop_device.lent(&watch));
    refused_allocation(&noop_device.device);
    draw(&mut context, slot).expect("the frame is not at fault");
    refused_allocation(&noop_device.device);
    assert_eq!(application.errors(), 3);
    draw(&mut context, slot).expect("nor is the next");
}

/// An error the application raises on another thread while a frame is
/// recorded is not the frame's either: no thread of the engine carries it.
#[test]
fn an_error_raised_on_the_applications_thread_during_a_frame_is_its_own() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (context, _slot) = drawn_on(noop_device.lent(&watch));

    let _engine = context.domain().enter();
    let device = noop_device.device.clone();
    std::thread::spawn(move || refused_allocation(&device))
        .join()
        .expect("the application's thread ran");
    assert_eq!(application.errors(), 1);

    refused_allocation(&noop_device.device);
    assert_eq!(application.errors(), 1, "this one is the engine's");
}

/// An error the engine's own work raised fails its frame, which is drawn
/// again, and never reaches the application's handler.
///
/// Red-check: leave `EngineCall` out of `GpuContext::draw_slot` and the application
/// hears the error of the frame's setup.
/// ```diff
/// src/gpu_context/draw.rs
/// -        let _engine = self.domain.enter();
///          if let SlotDraw::Frame { .. } = draw
/// ```
#[test]
fn an_error_of_a_frame_is_its_fault_and_not_the_applications() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (mut context, slot) = drawn_on(noop_device.lent(&watch));

    context.refuse_in_next_setup();
    let drawn = draw(&mut context, slot);
    assert_eq!(fault_of(&drawn), Some(GpuFault::Validation), "{drawn:?}");
    assert_eq!(application.errors(), 0);
    draw(&mut context, slot).expect("the next frame draws");
}

/// A pipeline the device refused is not kept: the next frame builds it again
/// (`device/built_once.rs` learns of the refusal through the watch).
///
/// Red-check: write the error to no record in `DeviceWatch::takes`, and the
/// refused pipeline stays in the device's table.
/// ```diff
/// src/device/watch.rs
/// -        let _in_a_window = errors.record(error);
/// +        let _ = (errors, error);
/// ```
#[test]
fn a_pipeline_refused_once_is_built_again() {
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (mut context, slot) = drawn_on(noop_device.lent(&watch));
    draw(&mut context, slot).expect("the frame that builds what it draws with");
    let table = context.domain().pipeline_table().clone();
    let label = table
        .watch
        .begun()
        .first()
        .cloned()
        .expect("the frame built a pipeline")
        .leak();
    let built = || {
        let begun = table.watch.begun();
        begun.iter().filter(|begun| *begun == label).count()
    };

    table.forget();
    context.painter = None;
    table.watch.refuse(label);
    let before = built();
    let drawn = draw(&mut context, slot);
    assert_eq!(fault_of(&drawn), Some(GpuFault::Validation), "{label}");
    assert_eq!(application.errors(), 0);
    draw(&mut context, slot).expect("the pipeline is built again");
    assert_eq!(built(), before + 2, "{label} in {FORMAT:?}");
}

/// What a warm-up thread is refused is the engine's too.
///
/// Red-check: leave `EngineCall` out of `Shared::work` and the application
/// hears of a pipeline it never asked for.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -        let _engine = self.domain.enter();
///          let mut asker = Asker::default();
/// ```
#[test]
fn a_refusal_on_a_warm_up_thread_is_the_engines() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (mut context, _slot) = drawn_on(noop_device.lent(&watch));
    let table = context.domain().pipeline_table().clone();
    table.watch.refuse("Intermediate Blit Pipeline");
    context.order([super::pipeline_warmup::Order::Presentation(
        wgpu::TextureFormat::Rgba8Unorm,
    )]);
    context.finish_warmup();
    assert!(
        table
            .watch
            .begun()
            .iter()
            .any(|label| *label == "Intermediate Blit Pipeline"),
        "the warm-up asked for it"
    );
    assert_eq!(application.errors(), 0);
}

/// An application that plans its own loading time starts no warm-up.
#[test]
fn a_host_device_that_turns_the_warm_up_off_starts_none() {
    let noop_device = NoopDevice::new();
    let watch = Application::default().installs(&noop_device.device);
    for warms in [true, false] {
        let (mut context, _slot) = drawn_on(noop_device.lent(&watch).warm_pipelines(warms));
        context.order([super::pipeline_warmup::Order::Presentation(
            wgpu::TextureFormat::Rgba8Unorm,
        )]);
        assert_eq!(context.warmup.is_some(), warms);
    }
}

/// A loss the application's callback told no one of is found by the next
/// frame: the device refuses its submission, and an empty one after it.
/// Every context on the device learns of it from the one that asked. It is found
/// by the first frame of a context too, which sets its painter up.
///
/// Red-check: ask the device nothing in `DeviceDomain::finds_a_loss` and the draw reads a
/// fault, not a loss; mark the asking domain alone; or resume the panic
/// wgpu answers a mapping with (`GpuContext::unwound_with_the_device`).
/// ```diff
/// src/device/domain.rs
/// -        let Some(watch) = &self.watch else {
/// +        let Some(watch) = None::<&DeviceWatch> else {
/// ```
/// ```diff
/// src/device/domain.rs
/// -            watch.lost();
/// ```
/// ```diff
/// src/gpu_context/refusal.rs
/// -        if caught.contain(|| self.domain.finds_a_loss()) != Some(true) {
/// +        if true {
/// ```
#[test]
fn a_loss_no_callback_passed_on_is_answered_by_the_next_draw() {
    for has_drawn in [true, false] {
        let noop_device = NoopDevice::new();
        Application::default().keeps_to_itself(&noop_device.device);
        let watch = DeviceWatch::forwarded();
        let (mut asks, slot) = drawn_on(noop_device.lent(&watch));
        let (rests, _) = drawn_on(noop_device.lent(&watch));
        if has_drawn {
            draw(&mut asks, slot).expect("a frame before the loss");
        }

        noop_device.lose();
        assert!(!asks.is_device_lost(), "nobody told the engine");
        let drawn = draw(&mut asks, slot);
        assert!(matches!(drawn, Err(Error::DeviceLost)), "{drawn:?}");
        assert!(asks.is_device_lost());
        assert!(rests.is_device_lost(), "the other context on the device");
    }
}

/// A loss the watch heard marks every context lost before any wake runs,
/// wakes each once, and reaches the application's own callback as well.
#[test]
fn a_loss_reaches_every_context_and_the_application() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let woken = Arc::new(AtomicUsize::new(0));
    let mut contexts: Vec<_> = (0..2)
        .map(|_| drawn_on(noop_device.lent(&watch)).0)
        .collect();
    let domains: Vec<_> = contexts
        .iter()
        .map(|context| Arc::downgrade(context.domain()))
        .collect();
    for context in &mut contexts {
        let (woken, domains) = (Arc::clone(&woken), domains.clone());
        context.on_device_lost(Arc::new(move || {
            let every_one_is_lost = domains
                .iter()
                .all(|domain| domain.upgrade().is_some_and(|domain| domain.is_lost()));
            woken.fetch_add(usize::from(every_one_is_lost), Ordering::SeqCst);
        }));
    }

    noop_device.lose();
    assert!(contexts.iter().all(RasterBackend::is_device_lost));
    assert_eq!(woken.load(Ordering::SeqCst), 2);
    assert_eq!(application.losses(), 1);
    watch.lost();
    assert_eq!(woken.load(Ordering::SeqCst), 2, "told once");

    let refused = GpuContext::try_on_host_device(noop_device.lent(&watch));
    assert!(matches!(refused, Err(Error::DeviceLost)), "{refused:?}");
}

/// A submission the device refuses is a fault of its frame though no handler
/// passed the error on, and the device is not lost.
///
/// Red-check: mark the domain lost whenever `Queue::submit` answers `None`;
/// or leave `note_refused_submission` out and the frame reads clean.
/// ```diff
/// src/device/domain.rs
/// -        if index.is_none() && !self.uses_error_scopes && self.watch.is_some() {
/// +        if index.is_none() {
/// +            self.mark_lost();
/// +        }
/// +        if index.is_none() && !self.uses_error_scopes && self.watch.is_some() {
/// ```
/// ```diff
/// src/device/domain.rs
/// -            self.errors.note_refused_submission();
/// ```
#[test]
fn an_invalid_submission_is_a_fault_and_not_a_loss() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    application.keeps_to_itself(&noop_device.device);
    let (mut context, slot) = drawn_on(noop_device.lent(&DeviceWatch::forwarded()));
    let domain = Arc::clone(context.domain());
    let buffer = |usage| {
        noop_device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("destroyed before its submission"),
            size: 16,
            usage,
            mapped_at_creation: false,
        })
    };
    let (from, to) = (
        buffer(wgpu::BufferUsages::COPY_SRC),
        buffer(wgpu::BufferUsages::COPY_DST),
    );

    let mut frame = domain.begin_frame_scope().expect("a frame opens");
    let mut encoder = noop_device
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&from, 0, &to, 0, 16);
    let commands = encoder.finish();
    from.destroy();
    let prepared = domain
        .prepare(
            crate::device::domain::SubmissionBuffers::from_iter([commands]),
            Vec::new(),
        )
        .expect("prepared");
    let submitted = domain.submit(prepared).expect("the device is there");
    assert!(submitted.is_none(), "wgpu refused the work");
    let fault = frame.fault().expect("the frame's fault");
    assert_eq!(fault.fault, GpuFault::Validation);
    drop(frame);

    assert_eq!(application.errors(), 1, "its handler kept the error");
    assert!(!domain.is_lost());
    draw(&mut context, slot).expect("the next frame draws");
}

/// Two interfaces draw on one device from two threads at once: a fault of
/// one is not the other's, and the application hears neither.
///
/// Red-check: name one record in every mark (`DeviceDomain::enter`) and the faulted
/// interface's frames read clean.
/// ```diff
/// src/device/domain.rs
/// -                EngineCaller::new(watch.clone(), Arc::clone(&self.errors)).enter()
/// +                static FIRST: std::sync::OnceLock<Arc<FrameErrors>> = std::sync::OnceLock::new();
/// +                let errors = Arc::clone(FIRST.get_or_init(|| Arc::clone(&self.errors)));
/// +                EngineCaller::new(watch.clone(), errors).enter()
/// ```
#[test]
fn two_painters_share_one_device_and_its_watch() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (healthy, faulted) = (
        drawn_on(noop_device.lent(&watch)),
        drawn_on(noop_device.lent(&watch)),
    );
    let together = std::sync::Barrier::new(2);
    // Each thread keeps what its frames answered until both are done: one that panicked at
    // once would leave the other at the barrier for ever.
    let (clean, refused) = std::thread::scope(|threads| {
        let together = &together;
        let clean = threads.spawn(move || {
            let (mut context, slot) = healthy;
            let frames = (0..20).map(|_| {
                together.wait();
                draw(&mut context, slot)
            });
            frames.collect::<Vec<_>>()
        });
        let refused = threads.spawn(move || {
            let (mut context, slot) = faulted;
            let frames = (0..20).map(|_| {
                context.painter = None;
                context.refuse_in_next_setup();
                together.wait();
                draw(&mut context, slot)
            });
            frames.collect::<Vec<_>>()
        });
        (
            clean.join().expect("the healthy interface drew"),
            refused.join().expect("the faulted interface drew"),
        )
    });
    for drawn in clean {
        drawn.expect("no fault of its own");
    }
    for drawn in refused {
        assert_eq!(fault_of(&drawn), Some(GpuFault::Validation), "{drawn:?}");
    }
    assert_eq!(application.errors(), 0);
}

/// A handler set after the watch's own takes the errors from it: a frame
/// could no longer be told from one the device refused, so none is opened,
/// and no context is made with that watch.
///
/// Red-check: read `FrameErrors::displaced` alone in
/// `DeviceDomain::hears_nothing`.
/// ```diff
/// src/device/domain.rs
/// -        self.errors.displaced() || self.watch.as_ref().is_some_and(DeviceWatch::is_displaced)
/// +        self.errors.displaced()
/// ```
#[test]
fn a_displaced_watch_draws_no_frame() {
    let noop_device = NoopDevice::new();
    let first = Application::default().installs(&noop_device.device);
    let (mut context, slot) = drawn_on(noop_device.lent(&first));
    draw(&mut context, slot).expect("a frame");

    let second = Application::default().installs(&noop_device.device);
    let drawn = draw(&mut context, slot);
    assert!(
        matches!(drawn, Err(Error::GpuErrorHandlerReplaced)),
        "{drawn:?}"
    );
    let refused = GpuContext::try_on_host_device(noop_device.lent(&first));
    assert!(
        matches!(refused, Err(Error::GpuErrorHandlerReplaced)),
        "{refused:?}"
    );
    let (mut context, slot) = drawn_on(noop_device.lent(&second));
    draw(&mut context, slot).expect("the watch that hears");
}

/// A lost device stays lost, since it is the application's to replace: no
/// request for another starts, and the next one it lends draws.
#[test]
fn a_lost_host_device_is_replaced_by_the_application_alone() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (mut context, slot) = drawn_on(noop_device.lent(&watch));
    draw(&mut context, slot).expect("a frame");
    noop_device.lose();

    assert_eq!(
        context.device_request_refusal(),
        Some(DeviceRequestRefusal::HostDevice)
    );
    let refused = context.request_device(
        crate::device::DeviceRequestId::new(std::num::NonZeroU64::MIN),
        crate::device::DeviceWaker::new(Arc::new(|| {})),
    );
    assert!(
        matches!(
            refused,
            Err(Error::DeviceRequestRefused {
                cause: DeviceRequestRefusal::HostDevice
            })
        ),
        "{refused:?}"
    );
    let same = context.replace_host_device(noop_device.lent(&watch));
    assert!(matches!(same, Err(Error::DeviceLost)), "{same:?}");

    let next = NoopDevice::new();
    let watch = application.installs(&next.device);
    let refused = context
        .replace_host_device(next.lent(&watch).memory_budget(1 << 24))
        .expect("the next device");
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(context.memory_budget, Some(1 << 24));
    draw(&mut context, slot).expect("a frame on the next device");

    context.refuse_in_next_setup();
    context.painter = None;
    let drawn = draw(&mut context, slot);
    assert_eq!(fault_of(&drawn), Some(GpuFault::Validation), "{drawn:?}");
    assert_eq!(application.errors(), 0, "its errors are the engine's still");
}

/// A standing slot (ADR-0554 §5) larger than the next device takes is named as the device is
/// replaced, and draws once it has a size the device does take.
///
/// Red-check: answer `Ok(true)` of a standing slot in `GpuContext`'s rebuild.
/// ```diff
/// src/gpu_context/rebuild.rs
/// -                    extent_within(max_dim, entry.target_format().1).map(|_| true)
/// +                    Ok(true)
/// ```
#[test]
fn a_standing_slot_past_the_next_devices_limit_is_named() {
    use flui_foundation::geometry::DeviceSize;

    use crate::executor::{SlotConfig, SlotTarget};

    let noop_device = NoopDevice::new();
    let watch = Application::default().installs(&noop_device.device);
    let mut context = GpuContext::try_on_host_device(noop_device.lent(&watch)).expect("a context");
    let slot = SlotMint::default().mint().expect("a slot");
    context
        .attach(
            slot,
            SlotTarget::Standing {
                size: DeviceSize::new(4096, 16),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            SlotConfig::default(),
        )
        .expect("attached");
    noop_device.lose();

    let next = NoopDevice::with_limits(wgpu::Limits {
        max_texture_dimension_2d: 2048,
        ..wgpu::Limits::default()
    });
    let watch = Application::default().installs(&next.device);
    let refused = context
        .replace_host_device(next.lent(&watch))
        .expect("the next device");
    assert!(
        matches!(refused[..], [(of, Error::InvalidTargetSize { .. })] if of == slot),
        "{refused:?}"
    );
    assert!(context.standing_image(slot).is_none());
    RasterBackend::resize(&mut context, slot, DeviceSize::new(16, 16)).expect("a size it takes");
    let drawn = context.render(
        slot,
        super::tests::drawn_frame(),
        &filled(Color::GREEN),
        flui_layer::DamageRegion::Unchanged,
        flui_layer::TrackTime::REST,
    );
    drawn.expect("a frame on the next device");
    assert!(context.standing_image(slot).is_some());
}

/// A device that lacks what the engine draws with is refused by name.
#[test]
fn a_device_below_the_engines_limits_is_refused_by_name() {
    let noop_device = NoopDevice::with_limits(wgpu::Limits {
        max_bind_groups: 1,
        ..wgpu::Limits::default()
    });
    let refused = GpuContext::try_on_host_device(noop_device.lent(&DeviceWatch::forwarded()));
    let Err(Error::HostDeviceLimits { missing }) = refused else {
        panic!("a device of one bind group is refused: {refused:?}");
    };
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].limit, "max_bind_groups");
    assert_eq!(missing[0].granted, 1);
}

/// The engine's own device asks for no mark: its handler hears the errors of
/// every thread, as before a device could be lent.
#[test]
fn the_engines_own_device_hears_every_thread_with_no_mark() {
    let noop_device = NoopDevice::new();
    let context = GpuContext::from_device(
        noop_device.instance.clone(),
        noop_device.adapter.clone(),
        noop_device.device.clone(),
        noop_device.queue.clone(),
        crate::device::recipe::DeviceRecipe::offscreen(wgpu::Features::empty()),
    );
    let _engine = context.domain().enter();
    assert!(crate::device::watch::EngineCaller::current().is_none());
    let device = noop_device.device.clone();
    std::thread::spawn(move || refused_allocation(&device))
        .join()
        .expect("the other thread ran");
    refused_allocation(&noop_device.device);
    assert_eq!(context.domain().frame_errors().take_log().len(), 2);
}

/// Work of a frame that asks the device for what it refuses, off the frame's
/// thread.
struct AsksTooMuch;

impl SideRecording for AsksTooMuch {
    fn record(&mut self, device: &wgpu::Device, _encoder: &mut FrameEncoder) {
        refused_allocation(device);
    }
}

/// What the encode worker is refused is the engine's, as on a warm-up thread.
///
/// Red-check: spawn the worker without the mark of the thread that starts it.
/// ```diff
/// src/device/encode_worker.rs
/// -    let caller = EngineCaller::current();
/// +    let caller: Option<EngineCaller> = None;
/// ```
#[test]
fn a_refusal_on_the_encode_worker_is_the_engines() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (context, _slot) = drawn_on(noop_device.lent(&watch));

    let _engine = context.domain().enter();
    let mut worker = EncodeWorker::default();
    let Ok(ticket) = worker.dispatch(&noop_device.device, AsksTooMuch) else {
        panic!("a machine of one core runs no worker, and this test needs one");
    };
    assert!(worker.join(ticket).is_ok());
    assert_eq!(application.errors(), 0);
}

/// A callback of the application's that panics inside the engine's submission
/// closes the context, as on the engine's own device, and says nothing of
/// the device: the panic goes on and nobody hears of a loss.
///
/// Red-check: let `DeviceDomain::finds_a_loss` answer from the ledger.
/// ```diff
/// src/device/domain.rs
/// +        if self.is_lost() {
/// +            return true;
/// +        }
///          if !watch.is_lost() {
/// ```
#[test]
fn a_panic_inside_a_submission_is_not_a_loss() {
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let (context, _slot) = drawn_on(noop_device.lent(&watch));
    let domain = Arc::clone(context.domain());

    let frame = domain.begin_frame_scope().expect("a frame opens");
    let prepared = domain
        .prepare(
            crate::device::domain::SubmissionBuffers::from_iter([noop_device
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default())
                .finish()]),
            Vec::new(),
        )
        .expect("prepared");
    // The poll before the submission runs the outer one; the inner one waits
    // for the submission itself.
    let queue = noop_device.queue.clone();
    noop_device.queue.on_submitted_work_done(move || {
        queue.on_submitted_work_done(|| panic!("the application's callback"));
    });
    let mut caught = FirstPanic::new();
    let submitted = caught.contain(|| domain.submit(prepared).map(drop));
    drop(frame);
    assert!(domain.is_lost(), "the panic closes the context");
    assert!(submitted.is_none(), "the callback ran in the submission");

    assert!(!context.unwound_with_the_device(&mut caught));
    assert!(caught.is_held(), "the panic is the application's to see");
    drop(caught.into_caught());
    assert!(!watch.is_lost());
    assert_eq!(application.losses(), 0);
}

/// What a wake captured may panic as it is dropped, a context already gone
/// having left its wake behind: every other context hears of the loss.
///
/// Red-check: drop a wake outside `contain_os_entry` in `DeviceWatch::lost`.
/// ```diff
/// src/device/watch.rs
///                  }
/// -                release(wake);
/// +                drop(wake);
/// ```
#[test]
fn a_wake_that_panics_as_it_drops_loses_no_other_contexts_loss() {
    struct PanicsOnDrop;
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("a capture of the owner's");
        }
    }
    let noop_device = NoopDevice::new();
    let application = Application::default();
    let watch = application.installs(&noop_device.device);
    let waking = |context: &mut GpuContext, held: PanicsOnDrop| {
        context.on_device_lost(Arc::new(move || {
            let _held = &held;
        }));
    };
    let (mut gone, _) = drawn_on(noop_device.lent(&watch));
    let (mut first, _) = drawn_on(noop_device.lent(&watch));
    let (mut last, _) = drawn_on(noop_device.lent(&watch));
    waking(&mut gone, PanicsOnDrop);
    waking(&mut first, PanicsOnDrop);
    let woken = Arc::new(AtomicUsize::new(0));
    let wakes = Arc::clone(&woken);
    last.on_device_lost(Arc::new(move || {
        wakes.fetch_add(1, Ordering::SeqCst);
    }));
    // The watch alone holds their wakes from here on.
    gone.loss_wake = None;
    first.loss_wake = None;
    drop(gone);

    noop_device.lose();
    assert!(first.is_device_lost());
    assert!(last.is_device_lost());
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    assert_eq!(application.losses(), 1);
}

/// The wakes of contexts already gone leave the watch as another context asks to hear of the loss,
/// and what they captured may panic as it is dropped: the one that asks is told all the same.
///
/// Red-check: drop the entries that leave the list outside `release` in
/// `DeviceWatch::tell_of_loss`.
/// ```diff
/// src/device/watch.rs
/// -        left.into_iter()
/// -            .filter_map(|(_, wake)| wake)
/// -            .for_each(release);
/// +        drop(left);
/// ```
#[test]
fn the_wakes_of_contexts_gone_panic_past_the_one_that_asks() {
    struct PanicsOnDrop;
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("a capture of the owner's");
        }
    }
    let noop_device = NoopDevice::new();
    let watch = Application::default().installs(&noop_device.device);
    let leaves_a_wake = || {
        let (mut gone, _) = drawn_on(noop_device.lent(&watch));
        let held = PanicsOnDrop;
        gone.on_device_lost(Arc::new(move || {
            let _held = &held;
        }));
        gone.loss_wake = None;
    };
    let (mut context, _slot) = drawn_on(noop_device.lent(&watch));
    leaves_a_wake();
    leaves_a_wake();
    let woken = Arc::new(AtomicUsize::new(0));
    let wakes = Arc::clone(&woken);
    context.on_device_lost(Arc::new(move || {
        wakes.fetch_add(1, Ordering::SeqCst);
    }));
    noop_device.lose();
    assert!(context.is_device_lost());
    assert_eq!(woken.load(Ordering::SeqCst), 1);
}

/// A device lost before its owner asked to hear of it wakes the owner as it
/// asks: no later loss would.
#[test]
fn a_loss_before_the_wake_was_asked_for_wakes_at_once() {
    let noop_device = NoopDevice::new();
    let watch = Application::default().installs(&noop_device.device);
    let (mut context, _slot) = drawn_on(noop_device.lent(&watch));
    noop_device.lose();
    let woken = Arc::new(AtomicUsize::new(0));
    let wakes = Arc::clone(&woken);
    context.on_device_lost(Arc::new(move || {
        wakes.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(woken.load(Ordering::SeqCst), 1);
}
