//! A raster executor on a device the application made and lends (ADR-0554 §6), on wgpu's no-op
//! backend: it draws, and a loss is the application's to answer.

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use flui_engine::{
    DeviceRequestRefusal, Error, GpuContext, RasterExecutor, RasterSender,
    device::{DeviceHealth, DeviceWatch, HostDevice},
    executor::{FrameStatus, RasterCommand, SendOutcome, SlotConfig, SlotId, SlotTarget},
    wgpu,
};
use flui_foundation::{
    FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    geometry::DeviceSize,
};
use flui_layer::{DamageRegion, FullReason, Scene, SceneSnapshot};

/// A device of the application's, and how often its own handler heard of a loss.
struct Application {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    watch: DeviceWatch,
    losses: Arc<AtomicUsize>,
}

impl Application {
    fn new() -> Self {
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
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("the application's device");
        let losses = Arc::new(AtomicUsize::new(0));
        let heard = Arc::clone(&losses);
        let watch = DeviceWatch::install(
            &device,
            |error| panic!("an error of the application's: {error}"),
            move |_reason, _message| {
                heard.fetch_add(1, Ordering::SeqCst);
            },
        );
        Self {
            instance,
            adapter,
            device,
            queue,
            watch,
            losses,
        }
    }

    fn lent(&self) -> HostDevice {
        HostDevice::new(
            self.instance.clone(),
            self.adapter.clone(),
            self.device.clone(),
            self.queue.clone(),
            self.watch.clone(),
        )
    }

    fn lose(&self) {
        self.device.destroy();
        let _polled = self.device.poll(wgpu::PollType::Poll);
    }
}

/// An executor on a lent device, with one offscreen slot.
struct Drawing {
    executor: RasterExecutor<GpuContext>,
    sender: RasterSender,
    slot: SlotId,
    epoch: FrameEpoch,
}

fn address() -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    }
}

impl Drawing {
    fn on(application: &Application) -> Self {
        let context = GpuContext::try_on_host_device(application.lent()).expect("a context");
        let (executor, sender) =
            RasterExecutor::new(context, Rc::new(flui_foundation::SystemClock), || {}, || {});
        let slot = sender.mint_slot().expect("a slot id");
        let attached = sender.send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(16, 16),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        });
        assert!(attached.is_ok(), "{attached:?}");
        Self {
            executor,
            sender,
            slot,
            epoch: FrameEpoch::ZERO,
        }
    }

    /// What became of one frame of an empty scene.
    fn frame(&mut self) -> Vec<FrameStatus> {
        self.epoch = self.epoch.next();
        let sent = self.sender.send(RasterCommand::Frame {
            slot: self.slot,
            snapshot: SceneSnapshot::new(
                FrameStamp::new(address(), self.epoch, SurfaceGeneration::ZERO),
                DamageRegion::Full(FullReason::FirstFrame),
                Scene::default(),
            ),
        });
        assert_eq!(sent.expect("accepted"), SendOutcome::Accepted);
        let _turned = self.executor.step();
        let mut settled = Vec::new();
        self.sender.drain_outcomes(self.slot, &mut settled);
        settled.into_iter().map(|frame| frame.status).collect()
    }
}

/// A lost device is the application's to replace: the executor asks for none and says so at once,
/// and an executor on the next device the application lends draws.
///
/// Red-check: answer `None` of a lent device in `GpuContext::device_request_refusal`.
#[test]
fn a_lost_device_is_given_up_at_once_and_the_next_one_lent_draws() {
    let first = Application::new();
    let mut drawing = Drawing::on(&first);
    assert_eq!(drawing.frame(), [FrameStatus::Presented]);
    assert_eq!(drawing.sender.device().health, DeviceHealth::Healthy);

    first.lose();
    let settled = drawing.frame();
    assert!(!settled.contains(&FrameStatus::Presented), "{settled:?}");
    assert_eq!(
        drawing.sender.device().health,
        DeviceHealth::GivenUp { attempts: 0 }
    );
    let failure = drawing.sender.take_device_failure();
    assert!(
        matches!(
            failure,
            Some(Error::DeviceRequestRefused {
                cause: DeviceRequestRefusal::HostDevice
            })
        ),
        "{failure:?}"
    );
    assert_eq!(first.losses.load(Ordering::SeqCst), 1);

    let mut next = Drawing::on(&Application::new());
    assert_eq!(next.frame(), [FrameStatus::Presented]);
}
