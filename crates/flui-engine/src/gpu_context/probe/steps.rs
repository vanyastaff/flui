//! The probe on a native host, one step at a time (ADR-0602 §3).

use std::{fmt, num::NonZeroU64, sync::Arc};

use flui_platform::{DisplayConnection, SurfaceTarget};
use web_time::Instant;

use super::{CheckedWindow, DeviceProbe};
use crate::{
    device::{
        DeviceRequestId, DeviceWaker, GpuDevice,
        backend::{Attempt, AttemptRefusal, BackendRefusal, Walk},
        request::DEVICE_REQUEST_DEADLINE,
    },
    error::{Error, Result},
    surface::{factory::checked_target, target::WindowTarget},
};

/// The part of a probe that asks the driver, for any thread.
///
/// It takes as long as the driver does: an owner that must not wait runs it
/// on a worker.
#[must_use = "a probe does nothing until its step runs"]
pub struct DriverStep {
    probe: Probe,
    /// The backend whose adapters passed the owner's step, to make a device on.
    chosen: Option<Candidates>,
}

/// What a [`DriverStep`] came to.
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a probe that is not over needs a surface or has its device, and an owner serves both"
)]
pub enum DriverAnswer {
    /// A backend listed its adapters: the owner says which present to its
    /// window.
    Adapters(SurfaceStep),
    /// A backend gave a device.
    Device(ProbedDevice),
}

/// The part of a probe that makes a surface, for the owner thread: a backend's
/// adapters, of which those that present to a window go on.
#[must_use = "the probe goes on with the step this one answers"]
pub struct SurfaceStep {
    probe: Probe,
    listed: Candidates,
}

/// The device a probe made on another thread.
pub struct ProbedDevice {
    device: GpuDevice,
    display: Arc<dyn DisplayConnection>,
}

static_assertions::assert_impl_all!(DriverStep: Send);
static_assertions::assert_impl_all!(DriverAnswer: Send);

/// What every step of one probe carries.
struct Probe {
    display: Arc<dyn DisplayConnection>,
    walk: Walk,
    started: Instant,
}

/// One backend's instance and its adapters, the preferred one first.
struct Candidates {
    attempt: Attempt,
    instance: wgpu::Instance,
    adapters: Vec<wgpu::Adapter>,
}

impl fmt::Debug for DriverStep {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DriverStep")
            .field("chosen", &self.chosen.as_ref().map(|chosen| chosen.attempt))
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for SurfaceStep {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SurfaceStep")
            .field("attempt", &self.listed.attempt)
            .field("adapters", &self.listed.adapters.len())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ProbeWorker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbeWorker")
            .field("ended", &self.has_ended())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ProbedDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbedDevice")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

impl DriverStep {
    /// How long an owner waits for one step: what an executor waits for the
    /// device it asks for itself.
    pub const DEADLINE: std::time::Duration = DEVICE_REQUEST_DEADLINE;

    pub(super) fn new(display: Arc<dyn DisplayConnection>) -> Self {
        Self::over(display, &super::attempts())
    }

    fn over(display: Arc<dyn DisplayConnection>, attempts: &[Attempt]) -> Self {
        Self {
            probe: Probe {
                display,
                walk: Walk::over(attempts),
                started: Instant::now(),
            },
            chosen: None,
        }
    }

    /// [`Self::run`] on a thread of its own, which calls `wake` once it is done.
    ///
    /// # Errors
    /// The operating system refused the thread; nothing was asked.
    pub fn run_on_worker(self, wake: Arc<dyn Fn() + Send + Sync>) -> Result<ProbeWorker> {
        ProbeWorker::start(wake, move || pollster::block_on(self.run()))
    }

    /// Make the device on the adapters the owner's step kept, or list the
    /// next backend's.
    ///
    /// # Errors
    /// [`Error::NoSupportedGpu`]: every backend refused, with why each did.
    pub async fn run(self) -> Result<DriverAnswer> {
        let Self { mut probe, chosen } = self;
        if let Some(chosen) = chosen {
            let attempt = chosen.attempt;
            match chosen.device().await {
                Ok(device) => {
                    super::log_answer(probe.started, Some(&device));
                    return Ok(DriverAnswer::Device(ProbedDevice {
                        device,
                        display: probe.display,
                    }));
                }
                Err(attempt_refusal) => probe.walk.refused(attempt, attempt_refusal),
            }
        }
        while let Some(attempt) = probe.walk.next_attempt() {
            match Candidates::list(attempt, &probe.display).await {
                Ok(listed) => return Ok(DriverAnswer::Adapters(SurfaceStep { probe, listed })),
                Err(attempt_refusal) => probe.walk.refused(attempt, attempt_refusal),
            }
        }
        super::log_answer(probe.started, None);
        Err(Error::NoSupportedGpu {
            tried: probe.walk.into_failures(),
        })
    }
}

/// A [`DriverStep`] under way on a thread of its own, for an owner that does
/// not wait for the driver.
///
/// Dropped before its answer is taken it waits for nothing: the answer goes
/// with the thread that gave it, which is never joined.
pub struct ProbeWorker {
    worker: crate::device::worker::DeviceWorker<DriverAnswer>,
    run: WorkerRun,
}

/// Whether a [`ProbeWorker`]'s thread still asks the driver, for an owner
/// that stopped waiting for its answer.
#[derive(Debug, Clone)]
pub struct WorkerRun(std::sync::Weak<()>);

impl WorkerRun {
    /// Whether the thread is done with the driver.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.0.strong_count() == 0
    }
}

impl ProbeWorker {
    /// Run `ask` on its own thread, then call `wake` from it.
    ///
    /// # Errors
    /// The operating system refused the thread; nothing was asked.
    fn start(
        wake: Arc<dyn Fn() + Send + Sync>,
        ask: impl FnOnce() -> Result<DriverAnswer> + Send + 'static,
    ) -> Result<Self> {
        let running = Arc::new(());
        let run = WorkerRun(Arc::downgrade(&running));
        let worker = crate::device::worker::DeviceWorker::start(
            DeviceRequestId::new(NonZeroU64::MIN),
            DeviceWaker::new(wake),
            move || {
                let answer = ask();
                // Before the wake; a panic drops it as this call unwinds.
                drop(running);
                answer
            },
        )?;
        Ok(Self { worker, run })
    }

    /// `start` with an answer a test gives when it likes.
    ///
    /// # Errors
    /// As [`DriverStep::run_on_worker`].
    #[cfg(feature = "testing")]
    pub fn scripted(
        wake: Arc<dyn Fn() + Send + Sync>,
        ask: impl FnOnce() -> Result<DriverAnswer> + Send + 'static,
    ) -> Result<Self> {
        Self::start(wake, ask)
    }

    /// Whether the thread is done, so [`Self::try_answer`] has its answer.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.run.has_ended()
    }

    /// Stop waiting for the answer, and keep only whether its thread ended.
    #[must_use]
    pub fn abandon(self) -> WorkerRun {
        self.run
    }

    /// The answer, once the thread gave it; `None` while it still asks.
    ///
    /// # Panics
    /// Resumes a panic of the thread (wgpu's error handler, a `tracing`
    /// subscriber).
    pub fn try_answer(&mut self) -> Option<Result<DriverAnswer>> {
        self.worker.try_answer()
    }
}

impl SurfaceStep {
    /// The step of a backend that listed `adapters` on `instance`, the last one
    /// its probe asks.
    #[cfg(feature = "testing")]
    pub(crate) fn listed(
        display: Arc<dyn DisplayConnection>,
        instance: wgpu::Instance,
        adapters: Vec<wgpu::Adapter>,
    ) -> Self {
        Self {
            probe: Probe {
                display,
                walk: Walk::over(&[]),
                started: Instant::now(),
            },
            listed: Candidates {
                attempt: Attempt {
                    backend: crate::device::GpuBackend::Vulkan,
                    backends: wgpu::Backends::empty(),
                    software: false,
                },
                instance,
                adapters,
            },
        }
    }

    /// Keep the adapters that present to `window`: a surface over it is made
    /// and dropped in this call. A backend that makes none, or whose adapters
    /// present to none, is refused, and the step answered asks the next one.
    ///
    /// # Errors
    /// This step again, when the window gives no surface now (it closed, or
    /// the system took its surface away): it waits for another window.
    #[cfg_attr(
        target_pointer_width = "64",
        expect(
            clippy::result_large_err,
            reason = "the step is handed back whole, once per window that is gone"
        )
    )]
    pub fn over(self, window: &Arc<dyn SurfaceTarget>) -> std::result::Result<DriverStep, Self> {
        match checked_target(&*self.probe.display, window) {
            Ok(target) => Ok(self.present(&target).0),
            Err(error) => {
                tracing::debug!(%error, "a GPU probe waits for a window that gives a surface");
                Err(self)
            }
        }
    }

    /// Keep the adapters that present to `target`, and the surface asked.
    fn present(
        mut self,
        target: &Arc<dyn WindowTarget>,
    ) -> (DriverStep, Option<wgpu::Surface<'static>>) {
        let attempt_refusal = match super::surface_on(&self.listed.instance, target) {
            Ok(surface) => {
                self.listed
                    .adapters
                    .retain(|adapter| adapter.is_surface_supported(&surface));
                if !self.listed.adapters.is_empty() {
                    return (self.any(), Some(surface));
                }
                AttemptRefusal::new(
                    BackendRefusal::NoAdapter,
                    "no adapter presents to the window",
                )
            }
            Err(attempt_refusal) => attempt_refusal,
        };
        self.probe
            .walk
            .refused(self.listed.attempt, attempt_refusal);
        let next = DriverStep {
            probe: self.probe,
            chosen: None,
        };
        (next, None)
    }

    /// Keep every adapter: there is no window to present to.
    fn any(self) -> DriverStep {
        DriverStep {
            probe: self.probe,
            chosen: Some(self.listed),
        }
    }
}

impl ProbedDevice {
    #[cfg(feature = "testing")]
    pub(crate) fn new(device: GpuDevice, display: Arc<dyn DisplayConnection>) -> Self {
        Self { device, display }
    }

    /// The device with the factory every surface on it is made with: on the
    /// owner thread, where surfaces are made.
    #[must_use]
    pub fn into_probe(self) -> DeviceProbe {
        super::answered(self.device, self.display, None)
    }
}

impl Candidates {
    /// The adapters `attempt`'s backend lists, or its refusal when it lists
    /// none.
    async fn list(
        attempt: Attempt,
        display: &Arc<dyn DisplayConnection>,
    ) -> std::result::Result<Self, AttemptRefusal> {
        let instance = super::instance_for(attempt, display);
        let mut adapters = instance.enumerate_adapters(attempt.backends).await;
        adapters.retain(|adapter| serves(attempt, adapter.get_info().device_type));
        if adapters.is_empty() {
            return Err(AttemptRefusal::new(
                BackendRefusal::NoAdapter,
                "the backend lists no adapter",
            ));
        }
        adapters.sort_by_key(|adapter| rank(adapter.get_info().device_type));
        Ok(Self {
            attempt,
            instance,
            adapters,
        })
    }

    /// The device of the first adapter that gives one, or the last refusal.
    async fn device(self) -> std::result::Result<GpuDevice, AttemptRefusal> {
        let mut last = AttemptRefusal::new(BackendRefusal::NoAdapter, "no adapter was chosen");
        for adapter in self.adapters {
            match super::device_of(&self.instance, adapter, self.attempt).await {
                Ok(device) => return Ok(device),
                Err(attempt_refusal) => last = attempt_refusal,
            }
        }
        Err(last)
    }
}

/// Whether an adapter of `kind` belongs to `attempt`: WARP's attempt takes
/// software alone, and the attempt for hardware Direct3D 12 leaves software to
/// it. A backend with no attempt for software takes what it lists (lavapipe).
fn serves(attempt: Attempt, kind: wgpu::DeviceType) -> bool {
    use crate::device::GpuBackend::{Dx12, Dx12Warp};
    let software = kind == wgpu::DeviceType::Cpu;
    match attempt.backend {
        Dx12 => !software,
        Dx12Warp => software,
        _ => true,
    }
}

/// wgpu's order for `PowerPreference::HighPerformance`, which a rebuild on
/// the same instance asks with: hardware before a type the driver does not
/// tell, software last.
fn rank(kind: wgpu::DeviceType) -> u8 {
    match kind {
        wgpu::DeviceType::DiscreteGpu => 1,
        wgpu::DeviceType::IntegratedGpu => 2,
        wgpu::DeviceType::Other => 3,
        wgpu::DeviceType::VirtualGpu => 4,
        wgpu::DeviceType::Cpu => 5,
    }
}

/// Every step in the caller's place, over the `first` window when there is
/// one, whose surface is kept.
pub(super) async fn in_one_place(
    display: Arc<dyn DisplayConnection>,
    first: Option<CheckedWindow>,
) -> Result<DeviceProbe> {
    let mut step = DriverStep::new(display);
    let mut surface = None;
    loop {
        match step.run().await? {
            DriverAnswer::Adapters(listed) => {
                // The refused backend's surface goes before the next backend
                // makes its own: Android gives a window to one at a time.
                drop(surface.take());
                (step, surface) = match &first {
                    Some((target, _)) => listed.present(target),
                    None => (listed.any(), None),
                };
            }
            DriverAnswer::Device(ProbedDevice { device, display }) => {
                return Ok(super::answered(device, display, first.zip(surface)));
            }
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::Arc;

    use flui_platform::{DisplayConnection, SurfaceTarget};

    use super::{DriverStep, SurfaceStep, rank, serves};
    use crate::{
        device::{
            GpuBackend,
            backend::{Attempt, BackendRefusal},
        },
        error::Error,
        testing::{FakeDisplay, FakeWindow, NoDisplay, noop_instance},
    };

    /// An attempt over no backend: its instance has no adapter and makes no
    /// surface.
    const NOTHING: Attempt = Attempt {
        backend: GpuBackend::Vulkan,
        backends: wgpu::Backends::empty(),
        software: false,
    };

    fn window() -> Arc<dyn SurfaceTarget> {
        Arc::new(FakeWindow::new(7))
    }

    fn adapters_of(instance: &wgpu::Instance) -> Vec<wgpu::Adapter> {
        pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
    }

    /// The one refusal a probe with no backend left ends with.
    fn refusal(step: DriverStep) -> BackendRefusal {
        match pollster::block_on(step.run()) {
            Err(Error::NoSupportedGpu { tried }) => match tried.as_slice() {
                [failure] => {
                    assert!(!failure.detail.is_empty(), "{failure:?}");
                    failure.reason
                }
                other => panic!("one backend was asked: {other:?}"),
            },
            other => panic!("no backend can answer: {other:?}"),
        }
    }

    /// A backend is refused at the step that failed: one that lists no adapter
    /// as `NoAdapter`, one that cannot make the window's surface as
    /// `SurfaceUnsupported`, and one whose adapters present to no window as
    /// `NoAdapter`; the probe goes on to the next backend after each.
    #[test]
    fn a_backend_is_refused_at_the_step_that_failed() {
        let display: Arc<dyn DisplayConnection> = Arc::new(FakeDisplay);
        assert_eq!(
            refusal(DriverStep::over(Arc::clone(&display), &[NOTHING])),
            BackendRefusal::NoAdapter,
        );

        let no_backend = super::super::instance_for(NOTHING, &display);
        let step = SurfaceStep::listed(Arc::clone(&display), no_backend, Vec::new())
            .over(&window())
            .expect("the fake window is on its display");
        assert_eq!(refusal(step), BackendRefusal::SurfaceUnsupported);

        // The no-op backend makes a surface and presents to none.
        let noop = noop_instance(&display);
        let adapters = adapters_of(&noop);
        assert_ne!(adapters.len(), 0, "the no-op backend has an adapter");
        let step = SurfaceStep::listed(display, noop, adapters)
            .over(&window())
            .expect("the fake window is on its display");
        assert_eq!(refusal(step), BackendRefusal::NoAdapter);
    }

    /// A window that gives no surface now refuses no backend: the step comes
    /// back with its adapters, for the next window.
    #[test]
    fn a_window_without_a_surface_leaves_the_step_waiting() {
        let nowhere: Arc<dyn DisplayConnection> = Arc::new(NoDisplay);
        let instance = noop_instance(&nowhere);
        let adapters = adapters_of(&instance);
        let count = adapters.len();
        assert!(count > 0, "the no-op backend has an adapter");
        let waiting = SurfaceStep::listed(nowhere, instance, adapters)
            .over(&window())
            .expect_err("a window on another display gives this probe no surface");
        assert_eq!(waiting.listed.adapters.len(), count);
    }

    /// Hardware comes before software, and Direct3D 12's software adapter
    /// answers WARP's attempt alone.
    #[test]
    fn hardware_is_asked_first_and_warp_for_its_own_attempt() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other, VirtualGpu};
        let mut kinds = [Cpu, Other, IntegratedGpu, VirtualGpu, DiscreteGpu];
        kinds.sort_by_key(|kind| rank(*kind));
        assert_eq!(kinds, [DiscreteGpu, IntegratedGpu, Other, VirtualGpu, Cpu]);

        let attempt = |backend| Attempt { backend, ..NOTHING };
        for (backend, hardware, software) in [
            (GpuBackend::Dx12, true, false),
            (GpuBackend::Dx12Warp, false, true),
            (GpuBackend::Vulkan, true, true),
            (GpuBackend::Gl, true, true),
            (GpuBackend::Metal, true, true),
        ] {
            let served = (
                serves(attempt(backend), DiscreteGpu),
                serves(attempt(backend), Cpu),
            );
            assert_eq!(served, (hardware, software), "{backend}");
        }
    }

    /// WARP, which Windows asks for after hardware Direct3D 12, reports a
    /// software adapter.
    #[cfg(windows)]
    #[test]
    fn warp_reports_a_software_adapter() {
        let warp = crate::device::backend::Family::Windows.order()[1];
        assert_eq!(warp.backend, GpuBackend::Dx12Warp);
        let step = DriverStep::over(Arc::new(NoDisplay), &[warp]);
        let Ok(super::DriverAnswer::Adapters(listed)) = pollster::block_on(step.run()) else {
            panic!("WARP ships with Windows");
        };
        let Ok(super::DriverAnswer::Device(probed)) = pollster::block_on(listed.any().run()) else {
            panic!("WARP gives a device");
        };
        let report = probed.device.report().expect("a probed device reports");
        assert_eq!(report.backend, GpuBackend::Dx12Warp);
        assert_eq!(
            report.kind,
            crate::device::AdapterKind::Software,
            "{report}"
        );
    }
}
