//! Device recipe, probed device handle, and wgpu instance policy
//! (ADR-0305 §2, §8; ADR-0458 §3 M4).

use std::{fmt, sync::Arc};

use flui_platform::DisplayConnection;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle};

use crate::{
    device::{
        adapter::{MAX_BOUND_RESOURCES, code_keeping_features, memory_blocks},
        backend::Attempt,
        report::DeviceReport,
    },
    error::{DeviceRequestRefusal, Error, Result},
};

/// How a context's device was requested, so a rebuild asks for the same kind
/// on the same instance (ADR-0305 §8).
#[derive(Debug, Clone, Copy)]
pub(crate) enum DeviceRecipe {
    /// The backend ADR-0244's probe chose, with the device
    /// `adapter::device_on` negotiates from the adapter's capabilities.
    Probed(Attempt),
    /// wgpu's default device plus whichever of these features the adapter
    /// offers: offscreen contexts.
    Offscreen {
        wanted_features: wgpu::Features,
        /// Only an adapter that draws in software (lavapipe, WARP) will do: its frames do not
        /// depend on the machine's graphics card, as goldens need.
        in_software: bool,
    },
    /// None: an application made the device and makes the next one
    /// ([`HostDevice`](crate::device::HostDevice)).
    HostDevice,
}

impl DeviceRecipe {
    /// An offscreen context's device, on the adapter wgpu prefers.
    pub(crate) const fn offscreen(wanted_features: wgpu::Features) -> Self {
        Self::Offscreen {
            wanted_features,
            in_software: false,
        }
    }

    /// The report of a device this recipe asked `adapter` for: `None` for an
    /// offscreen device or an application's, which no backend attempt chose.
    pub(crate) fn report(self, adapter: &wgpu::Adapter) -> Option<DeviceReport> {
        match self {
            Self::Probed(attempt) => Some(DeviceReport::from_adapter(attempt, adapter)),
            Self::Offscreen { .. } | Self::HostDevice => None,
        }
    }

    const fn not_the_engines() -> Error {
        Error::DeviceRequestRefused {
            cause: DeviceRequestRefusal::HostDevice,
        }
    }

    /// An adapter on `instance` that presents to `surface` when one is named,
    /// and its device.
    pub(crate) async fn request(
        self,
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'static>>,
    ) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
        let adapter = self.adapter(instance, surface).await?;
        let (device, queue) = self.device(&adapter).await?;
        Ok((adapter, device, queue))
    }

    /// An adapter on `instance` that presents to `surface` when one is named:
    /// what the rebuild asks on the executor's thread, since the surface is a
    /// slot's (ADR-0305 §8).
    pub(crate) async fn adapter(
        self,
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'static>>,
    ) -> Result<wgpu::Adapter> {
        match self {
            Self::Probed(attempt) => {
                crate::device::adapter::adapter_for(instance, attempt, surface).await
            }
            Self::Offscreen { in_software, .. } => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    force_fallback_adapter: in_software
                        || std::env::var_os("FLUI_TRIAL_SOFT").is_some(),
                    ..crate::device::adapter::trusted_adapter_options(
                        wgpu::PowerPreference::from_env()
                            .unwrap_or(wgpu::PowerPreference::HighPerformance),
                        surface,
                    )
                })
                .await
                .map_err(Error::adapter_request),
            Self::HostDevice => Err(Self::not_the_engines()),
        }
    }

    /// This recipe's device on `adapter`: what the rebuild asks on a worker,
    /// since the driver may take hundreds of milliseconds to answer it.
    pub(crate) async fn device(
        self,
        adapter: &wgpu::Adapter,
    ) -> Result<(wgpu::Device, wgpu::Queue)> {
        match self {
            Self::Probed(_) => crate::device::adapter::device_on(adapter)
                .await
                .map(|(_, device, queue)| (device, queue)),
            Self::Offscreen {
                wanted_features, ..
            } => offscreen_device(adapter, wanted_features).await,
            Self::HostDevice => Err(Self::not_the_engines()),
        }
    }
}

/// An offscreen context's device on `adapter`.
///
/// Uses wgpu's default limits (but for the bindings Direct3D 12 makes room for) rather than
/// `adapter::device_on`'s surface-probed limits, enabling what keeps compiled code
/// between runs (ADR-0513 §4) and `TIMESTAMP_QUERY` (ADR-0388) whenever `adapter` supports
/// them alongside `wanted_features`.
pub(crate) async fn offscreen_device(
    adapter: &wgpu::Adapter,
    wanted_features: wgpu::Features,
) -> Result<(wgpu::Device, wgpu::Queue)> {
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("FLUI GPU Context Device"),
            required_features: adapter.features()
                & (wanted_features
                    | code_keeping_features(adapter.get_info().backend)
                    | wgpu::Features::TIMESTAMP_QUERY),
            required_limits: wgpu::Limits {
                max_non_sampler_bindings: MAX_BOUND_RESOURCES,
                ..wgpu::Limits::default()
            },
            memory_hints: memory_blocks(),
            ..Default::default()
        })
        .await
        .map_err(Error::device_creation)
}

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

impl fmt::Debug for GpuDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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

/// The host's display connection as wgpu's instance holds it: one clone of the
/// host's `Arc`, kept for the instance's life.
pub(crate) struct HeldDisplay(pub(crate) Arc<dyn DisplayConnection>);

impl fmt::Debug for HeldDisplay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HeldDisplay")
    }
}

impl HasDisplayHandle for HeldDisplay {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}

/// The instance descriptor of one backend attempt over `display`: made on the
/// display when it answers one, without a display when it answers none (a
/// headless host), which only offscreen slots and no window can use.
pub(crate) fn instance_descriptor(
    display: &Arc<dyn DisplayConnection>,
    backends: wgpu::Backends,
    backend_options: wgpu::BackendOptions,
) -> wgpu::InstanceDescriptor {
    let base = if display.display_handle().is_ok() {
        wgpu::InstanceDescriptor::new_with_display_handle(Box::new(HeldDisplay(Arc::clone(
            display,
        ))))
    } else {
        wgpu::InstanceDescriptor::new_without_display_handle()
    };
    wgpu::InstanceDescriptor {
        backends,
        backend_options,
        ..base
    }
}

/// Whether DX12 windows are presented through DirectComposition: always, unless
/// opted out with `FLUI_DX12_NO_DCOMP=1`.
pub(crate) fn presents_through_composition() -> bool {
    std::env::var_os("FLUI_DX12_NO_DCOMP").is_none()
}

/// DX12 backend options for an instance whose windows a host shows: swap
/// chains presented through DirectComposition (`CreateSwapChainForComposition`
/// and an `IDCompositionVisual` wgpu makes, where the host gives no layers) instead
/// of the redirection bitmap of `CreateSwapChainForHwnd`, where
/// [`presents_through_composition`] says so.
/// With `host_waits` the host waits for each swap chain's room before it starts
/// a frame, so wgpu makes the waitable object and never waits on it (ADR-0495).
pub(crate) fn dx12_options(host_waits: bool) -> wgpu::Dx12BackendOptions {
    let latency_waitable_object = if host_waits {
        wgpu::Dx12UseFrameLatencyWaitableObject::DontWait
    } else {
        wgpu::Dx12UseFrameLatencyWaitableObject::Wait
    };
    let presentation_system = if presents_through_composition() {
        wgpu::Dx12SwapchainKind::DxgiFromVisual
    } else {
        tracing::debug!("DX12 DComp presentation disabled via FLUI_DX12_NO_DCOMP");
        wgpu::Dx12SwapchainKind::default()
    };
    wgpu::Dx12BackendOptions {
        presentation_system,
        latency_waitable_object,
        ..Default::default()
    }
}
