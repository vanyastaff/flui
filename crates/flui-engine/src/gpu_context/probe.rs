//! ADR-0244 decision 1's backend probe: each backend attempt in an instance
//! of its own, over a window when there is one, until one answers with a
//! device (ADR-0305 §2, §8).
//!
//! On a native host the probe goes in steps, since a surface is made on the
//! owner thread and the driver may take seconds over the rest (ADR-0602 §3):
//! a [`DriverStep`] runs on any thread and lists a backend's adapters or makes
//! the device, a [`SurfaceStep`] runs on the owner between the two and keeps
//! the adapters that present to its window. The bootstrap runs the steps in
//! one place ([`GpuContext::probe`]); the owner of a given-up device runs the
//! driver's on a worker, since the backend whose rebuilds exhausted the
//! backoff may be the cause, and the context adopts the device they answer
//! ([`RasterCommand::RetryDevice`](crate::executor::RasterCommand::RetryDevice)).
//!
//! The web has one thread and an order of its own: a canvas keeps the first
//! context kind it hands out, so WebGPU gets its device before it claims the
//! canvas.

use std::sync::Arc;

use flui_platform::{DisplayConnection, SurfaceTarget};

use crate::{
    device::{
        backend::{Attempt, BackendRefusal, Refused},
        recipe::{DeviceRecipe, GpuDevice, dx12_options, instance_descriptor},
    },
    error::Result,
    gpu_context::GpuContext,
    surface::{
        factory::{PendingSurface, SurfaceFactory, checked_target},
        target::WindowTarget,
    },
};

#[cfg(not(target_arch = "wasm32"))]
mod steps;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use steps::{DriverAnswer, DriverStep, ProbeWorker, ProbedDevice, SurfaceStep, WorkerRun};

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

/// A window the factory's checks passed: the target the surface holds and
/// the one the slot tells before each present.
type CheckedWindow = (Arc<dyn WindowTarget>, Arc<dyn SurfaceTarget>);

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
    /// - [`Error::SurfaceTargetUnavailable`](crate::Error::SurfaceTargetUnavailable) or
    ///   [`Error::SurfaceOnForeignDisplay`](crate::Error::SurfaceOnForeignDisplay): `first` fails the factory's
    ///   checks, before any GPU work.
    /// - [`Error::NoSupportedGpu`](crate::Error::NoSupportedGpu): no backend gave a device, with why
    ///   each one failed.
    pub async fn probe(
        display: Arc<dyn DisplayConnection>,
        first: Option<Arc<dyn SurfaceTarget>>,
    ) -> Result<DeviceProbe> {
        let first = first
            .map(|target| checked_target(&*display, &target).map(|leased| (leased, target)))
            .transpose()?;
        #[cfg(not(target_arch = "wasm32"))]
        let probe = steps::in_one_place(display, first).await;
        #[cfg(target_arch = "wasm32")]
        let probe = web::probe(display, first).await;
        probe
    }

    /// The same probe one step at a time, for an owner that asks the driver
    /// on a worker ([`DriverStep::run`]) and makes surfaces itself.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn probe_in_steps(display: Arc<dyn DisplayConnection>) -> DriverStep {
        DriverStep::new(display)
    }
}

/// The attempts of this target's order that `WGPU_BACKEND` allows.
fn attempts() -> Vec<Attempt> {
    crate::device::backend::attempts(
        crate::device::backend::Family::CURRENT.order(),
        wgpu::Backends::from_env(),
    )
}

/// An instance over `display` for `attempt` alone.
fn instance_for(attempt: Attempt, display: &Arc<dyn DisplayConnection>) -> wgpu::Instance {
    #[cfg(test)]
    crate::gpu_context::INSTANCES_CREATED.with(|created| created.set(created.get() + 1));
    wgpu::Instance::new(instance_descriptor(
        display,
        attempt.backends,
        wgpu::BackendOptions {
            dx12: dx12_options(display.waits_for_room()),
            ..Default::default()
        },
    ))
}

/// A surface of `instance` over `target`, or the refusal of a backend that
/// makes none.
fn surface_on(
    instance: &wgpu::Instance,
    target: &Arc<dyn WindowTarget>,
) -> std::result::Result<wgpu::Surface<'static>, Refused> {
    instance
        .create_surface(Arc::clone(target))
        .map_err(|error| Refused::new(BackendRefusal::SurfaceUnsupported, error))
}

/// The device `attempt` answered on `adapter`, or its refusal.
async fn device_of(
    instance: &wgpu::Instance,
    adapter: wgpu::Adapter,
    attempt: Attempt,
) -> std::result::Result<GpuDevice, Refused> {
    let (_, device, queue) = crate::device::adapter::device_on(&adapter)
        .await
        .map_err(|error| Refused::new(BackendRefusal::DeviceRefused, error))?;
    Ok(GpuDevice {
        instance: instance.clone(),
        adapter,
        device,
        queue,
        recipe: DeviceRecipe::Probed(attempt),
    })
}

/// Log what the probe that began at `started` came to: the report of the
/// device handed on, so the log and the host read one answer.
fn log_answer(started: web_time::Instant, answered: Option<&GpuDevice>) {
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let Some(device) = answered else {
        tracing::warn!(
            target: "flui.gpu",
            {
                event.public = "gpu_probe",
                elapsed_ms,
            },
            "no GPU backend gave a device"
        );
        return;
    };
    if let Some(report) = device.report() {
        tracing::info!(
            target: "flui.gpu",
            {
                event.public = "gpu_probe",
                backend.public = %report.backend,
                adapter.public = %report.adapter,
                kind.public = %report.kind,
                reduced_limits.public = ?report.reduced_limits,
                elapsed_ms,
            },
            "GPU backend selected"
        );
    }
}

/// The probe's answer for the owner thread: `device`, the factory over its
/// instance and the first window's surface on it.
fn answered(
    device: GpuDevice,
    display: Arc<dyn DisplayConnection>,
    first: Option<(CheckedWindow, wgpu::Surface<'static>)>,
) -> DeviceProbe {
    let first_surface = first.map(|((leased, target), surface)| {
        PendingSurface::new(
            leased,
            target,
            (surface, &device.instance),
            display.waits_for_room(),
        )
    });
    DeviceProbe {
        factory: SurfaceFactory::new(device.instance.clone(), display),
        device,
        first_surface,
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::Arc;

    use flui_platform::DisplayConnection;

    use crate::device::GpuBackend;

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
            backend: device.adapter.get_info().backend,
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
