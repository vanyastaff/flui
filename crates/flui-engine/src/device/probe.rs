//! ADR-0244 decision 1's backend probe: each backend attempt in an instance
//! of its own, over the first window when there is one, until one answers
//! with a device (ADR-0305 §2, §8).
//!
//! The bootstrap runs it once for the context it makes; the owner runs it
//! again when the application asks to retry a device whose rebuilds were
//! given up, since the backend whose rebuilds exhausted the backoff may be
//! the cause, and the context adopts the device it answers
//! ([`RasterCommand::RetryDevice`](crate::executor::RasterCommand::RetryDevice)).

use std::sync::Arc;

use flui_platform::{DisplayConnection, SurfaceTarget};

use crate::{
    device::{
        backend::{Attempt, BackendRefusal, GpuBackend, Refused},
        report::DeviceReport,
    },
    error::{Error, Result},
    gpu_context::{DeviceRecipe, GpuContext},
    surface::factory::{PendingSurface, SurfaceFactory, checked_target, instance_descriptor},
};

/// A device the probe answered, on an instance of its own, for a context to
/// be made on or to adopt in place of a device it gave up on.
///
/// `Send`, so the owner that probed hands it to a raster thread.
pub struct GpuDevice {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    /// How a rebuild on this instance asks for its next device.
    pub(crate) recipe: DeviceRecipe,
}

impl std::fmt::Debug for GpuDevice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GpuDevice")
            .field("adapter", &self.adapter.get_info().name)
            .finish_non_exhaustive()
    }
}

impl GpuDevice {
    /// The device this is: its backend, its adapter and the limits the
    /// adapter lowered. `None` for a device no backend attempt chose (the
    /// testing kit's no-op probe).
    #[must_use]
    pub fn report(&self) -> Option<DeviceReport> {
        self.recipe.report(&self.adapter)
    }
}

static_assertions::assert_impl_all!(GpuDevice: Send);

/// What the probe made: the device, the owner's factory over the device's
/// instance, and the first window's surface on that instance when there was
/// one ([`GpuContext::probe`]).
#[non_exhaustive]
pub struct DeviceProbe {
    /// The device, for a new context or the context that adopts it.
    pub device: GpuDevice,
    /// The owner's factory over the device's instance: every window's
    /// surface is made with it from now on.
    pub factory: SurfaceFactory,
    /// The first window's surface, on the device's instance.
    pub first_surface: Option<PendingSurface>,
}

impl std::fmt::Debug for DeviceProbe {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceProbe")
            .field("device", &self.device)
            .field("first_surface", &self.first_surface.is_some())
            .finish_non_exhaustive()
    }
}

/// One backend attempt's instance, adapter, device and the first window's
/// surface.
struct Answered {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    first: Option<wgpu::Surface<'static>>,
    /// The backend attempt that answered, for a rebuild to ask the same.
    attempt: Attempt,
}

impl GpuContext {
    /// Run ADR-0244 decision 1's probe on the host's `display`: the
    /// preferred backend, then its fallback, each in an instance of its own,
    /// over the `first` window when there is one, so the adapter chosen
    /// presents to it; `WGPU_BACKEND` keeps only the backends it names.
    ///
    /// The probe blocks a native owner for as long as the drivers take, and
    /// logs how long that was (`gpu_probe` on the `flui.gpu` target).
    ///
    /// # Errors
    /// - [`Error::SurfaceTargetUnavailable`] or
    ///   [`Error::SurfaceOnForeignDisplay`]: `first` fails the factory's
    ///   checks, before any GPU work.
    /// - [`Error::NoSupportedGpu`]: no backend gave a device, with why
    ///   each one failed.
    pub async fn probe(
        display: Arc<dyn DisplayConnection>,
        first: Option<Arc<dyn SurfaceTarget>>,
    ) -> Result<DeviceProbe> {
        let started = web_time::Instant::now();
        let first = first
            .map(|target| checked_target(&*display, &target).map(|leased| (leased, target)))
            .transpose()?;
        let attempts = crate::device::backend::attempts(
            crate::device::backend::Family::CURRENT.order(),
            wgpu::Backends::from_env(),
        );
        let leased = first.as_ref().map(|(leased, _)| leased);
        let display_ref = &display;
        let answered = crate::device::backend::first_answering(&attempts, |attempt| {
            answer(attempt, display_ref, leased)
        })
        .await;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let (_, answered) = answered.map_err(|tried| {
            tracing::warn!(
                target: "flui.gpu",
                event = "gpu_probe",
                elapsed_ms,
                "no GPU backend gave a device"
            );
            Error::NoSupportedGpu { tried }
        })?;
        let Answered {
            instance,
            adapter,
            device,
            queue,
            first: surface,
            attempt,
        } = answered;
        let first_surface = match (first, surface) {
            (Some((leased, target)), Some(surface)) => {
                Some(PendingSurface::new(leased, target, surface))
            }
            _ => None,
        };
        let factory = SurfaceFactory::new(instance.clone(), display);
        let device = GpuDevice {
            instance,
            adapter,
            device,
            queue,
            recipe: DeviceRecipe::Probed(attempt),
        };
        // The report of the device handed on, so the log and the host read
        // one answer.
        if let Some(report) = device.report() {
            tracing::info!(
                target: "flui.gpu",
                event = "gpu_probe",
                backend = %report.backend,
                adapter = %report.adapter,
                kind = %report.kind,
                reduced_limits = ?report.reduced_limits,
                elapsed_ms,
                "GPU backend selected"
            );
        }
        Ok(DeviceProbe {
            device,
            factory,
            first_surface,
        })
    }
}

/// One backend attempt: an instance over `display` for `attempt` alone, the
/// first window's surface on it, an adapter that presents to it, and its
/// device; or the step that refused it.
async fn answer(
    attempt: Attempt,
    display: &Arc<dyn DisplayConnection>,
    first: Option<&Arc<dyn crate::surface::target::WindowTarget>>,
) -> std::result::Result<Answered, Refused> {
    #[cfg(test)]
    crate::gpu_context::INSTANCES_CREATED.with(|created| created.set(created.get() + 1));
    let instance = wgpu::Instance::new(instance_descriptor(
        display,
        attempt.backends,
        wgpu::BackendOptions {
            dx12: crate::surface::present::dx12_options(),
            ..Default::default()
        },
    ));
    let surface = |instance: &wgpu::Instance| {
        first
            .map(|target| {
                instance
                    .create_surface(Arc::clone(target))
                    .map_err(|error| Refused::new(BackendRefusal::SurfaceUnsupported, error))
            })
            .transpose()
    };
    // A canvas keeps the first context kind it hands out, so WebGPU gets its
    // device before it claims the canvas: a browser that exposes WebGPU but
    // refuses the adapter or device leaves the canvas free for WebGL2.
    if attempt.backend == GpuBackend::WebGpu {
        let (adapter, device, queue) = adapter_and_device(&instance, attempt, None).await?;
        let first = surface(&instance)?;
        return Ok(Answered {
            instance,
            adapter,
            device,
            queue,
            first,
            attempt,
        });
    }
    let first = surface(&instance)?;
    let (adapter, device, queue) = adapter_and_device(&instance, attempt, first.as_ref()).await?;
    Ok(Answered {
        instance,
        adapter,
        device,
        queue,
        first,
        attempt,
    })
}

/// The adapter `attempt` asks `instance` for, one that presents to `surface`
/// when one is given, and its device; or the step that refused it.
async fn adapter_and_device(
    instance: &wgpu::Instance,
    attempt: Attempt,
    surface: Option<&wgpu::Surface<'static>>,
) -> std::result::Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), Refused> {
    let adapter = crate::device::adapter::adapter_for(instance, attempt, surface)
        .await
        .map_err(|error| Refused::new(BackendRefusal::NoAdapter, error))?;
    let (_, device, queue) = crate::device::adapter::device_on(&adapter)
        .await
        .map_err(|error| Refused::new(BackendRefusal::DeviceRefused, error))?;
    Ok((adapter, device, queue))
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::Arc;

    use flui_platform::{DisplayConnection, SurfaceTarget};

    use super::answer;
    use crate::{
        device::backend::{Attempt, BackendRefusal, GpuBackend},
        surface::factory::checked_target,
        testing::{FakeDisplay, FakeWindow},
    };

    /// A backend is refused at the step that failed, with wgpu's words: one
    /// that offers no adapter as `NoAdapter`, and one that cannot make the
    /// first window's surface as `SurfaceUnsupported`, before any adapter
    /// is asked for.
    #[test]
    fn a_backend_is_refused_at_the_step_that_failed() {
        let display: Arc<dyn DisplayConnection> = Arc::new(FakeDisplay);
        // An instance over no backend: it has no adapter and makes no surface.
        let nothing = Attempt {
            backend: GpuBackend::Vulkan,
            backends: wgpu::Backends::empty(),
            software: false,
        };
        let window: Arc<dyn SurfaceTarget> = Arc::new(FakeWindow::new(7));
        let leased = checked_target(&*display, &window).expect("the fake window is on its display");
        for (first, refusal) in [
            (None, BackendRefusal::NoAdapter),
            (Some(&leased), BackendRefusal::SurfaceUnsupported),
        ] {
            match pollster::block_on(answer(nothing, &display, first)) {
                Ok(_) => panic!("{refusal:?}: an instance over no backend gave a device"),
                Err(refused) => {
                    assert_eq!(refused.reason, refusal, "{}", refused.detail);
                    assert!(!refused.detail.is_empty(), "{refusal:?}");
                }
            }
        }
    }

    /// WARP, which Windows asks for after hardware Direct3D 12, reports a
    /// software adapter.
    #[cfg(windows)]
    #[test]
    fn warp_reports_a_software_adapter() {
        let warp = crate::device::backend::Family::Windows.order()[1];
        assert_eq!(warp.backend, GpuBackend::Dx12Warp);
        let display: Arc<dyn DisplayConnection> = Arc::new(crate::testing::NoDisplay);
        let answered = match pollster::block_on(answer(warp, &display, None)) {
            Ok(answered) => answered,
            Err(refused) => panic!("WARP ships with Windows: {refused:?}"),
        };
        let report = crate::device::report::DeviceReport::from_adapter(warp, &answered.adapter);
        assert_eq!(report.backend, GpuBackend::Dx12Warp);
        assert_eq!(
            report.kind,
            crate::device::AdapterKind::Software,
            "{report}"
        );
    }

    /// What drivers name a rasterizer that runs on the CPU: Mesa's lavapipe
    /// (Vulkan, named after its llvmpipe core) and llvmpipe (GL), Google's
    /// SwiftShader, and WARP.
    const CPU_RASTERIZERS: [&str; 4] = [
        "llvmpipe",
        "lavapipe",
        "SwiftShader",
        "Microsoft Basic Render Driver",
    ];

    /// The device the probe hands on reports what it is: a backend of the
    /// host's order, software exactly when the adapter is a CPU rasterizer
    /// (CI's lavapipe, WARP) and on WARP's backend whenever it is WARP, and
    /// the limits the created device was granted below what the engine asks
    /// for. Without a GPU it fails under `FLUI_REQUIRE_GPU`, which CI's GPU
    /// step sets over lavapipe, and is skipped otherwise.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_probed_device_reports_the_adapter_and_limits_it_was_granted() {
        use crate::device::{
            AdapterKind,
            adapter::{GpuCapabilities, negotiated_limits},
            backend::Family,
        };

        let display: Arc<dyn DisplayConnection> = Arc::new(crate::testing::NoDisplay);
        let probe = match pollster::block_on(crate::GpuContext::probe(display, None)) {
            Ok(probe) => probe,
            Err(error) => {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                    "FLUI_REQUIRE_GPU is set, but the probe gave no device: {error}"
                );
                eprintln!("skipped: no GPU device ({error})");
                return;
            }
        };
        let device = probe.device;
        let report = device.report().expect("a device the probe chose reports");
        assert!(
            Family::CURRENT
                .order()
                .iter()
                .any(|attempt| attempt.backend == report.backend),
            "{report}"
        );
        assert_eq!(report.adapter, device.adapter.get_info().name);
        let on_the_cpu = CPU_RASTERIZERS
            .iter()
            .any(|name| report.adapter.contains(name));
        assert_eq!(report.kind == AdapterKind::Software, on_the_cpu, "{report}");
        if report.adapter.contains("Microsoft Basic Render Driver") {
            assert_eq!(report.backend, GpuBackend::Dx12Warp, "{report}");
        }
        // The device holds the limits it was asked for: what the engine
        // wants of it falls short exactly where the report says.
        let granted = GpuCapabilities {
            features: device.device.features(),
            limits: device.device.limits(),
        };
        assert_eq!(
            report.reduced_limits,
            negotiated_limits(&granted).reduced,
            "{report}"
        );
    }
}
