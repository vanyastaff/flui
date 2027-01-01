//! The probe on the web: one thread, and the canvas claimed as late as the
//! backend allows.

use std::sync::Arc;

use flui_platform::DisplayConnection;

use super::{CheckedWindow, DeviceProbe};
use crate::{
    device::{
        backend::{Attempt, AttemptRefusal, BackendRefusal, GpuBackend, first_answering},
        recipe::GpuDevice,
    },
    error::{Error, Result},
    surface::target::WindowTarget,
};

/// Ask each backend in turn over the `first` canvas when there is one.
pub(super) async fn probe(
    display: Arc<dyn DisplayConnection>,
    first: Option<CheckedWindow>,
) -> Result<DeviceProbe> {
    let started = web_time::Instant::now();
    let canvas = first.as_ref().map(|(leased, _)| leased);
    let display_ref = &display;
    let result = first_answering(&super::attempts(), |attempt| {
        ask(attempt, display_ref, canvas)
    })
    .await;
    super::log_answer(started, result.as_ref().ok().map(|(_, (device, _))| device));
    let (_, (device, surface)) = result.map_err(|tried| Error::NoSupportedGpu { tried })?;
    Ok(super::answered(device, display, first.zip(surface)))
}

/// One backend attempt over `canvas`: its device and the canvas's surface, or
/// the step that refused it.
async fn ask(
    attempt: Attempt,
    display: &Arc<dyn DisplayConnection>,
    canvas: Option<&Arc<dyn WindowTarget>>,
) -> std::result::Result<(GpuDevice, Option<wgpu::Surface<'static>>), AttemptRefusal> {
    let instance = super::instance_for(attempt, display);
    let surface = || {
        canvas
            .map(|target| super::surface_on(&instance, target))
            .transpose()
    };
    // A canvas keeps the first context kind it hands out, so WebGPU gets its
    // device before it claims the canvas: a browser that exposes WebGPU but
    // refuses the adapter or device leaves the canvas free for WebGL2.
    if attempt.backend == GpuBackend::WebGpu {
        let device = device_for(&instance, attempt, None).await?;
        let surface = surface()?;
        return Ok((device, surface));
    }
    let surface = surface()?;
    let device = device_for(&instance, attempt, surface.as_ref()).await?;
    Ok((device, surface))
}

/// The device on the adapter `attempt` asks `instance` for, one that presents
/// to `surface` when one is given.
async fn device_for(
    instance: &wgpu::Instance,
    attempt: Attempt,
    surface: Option<&wgpu::Surface<'static>>,
) -> std::result::Result<GpuDevice, AttemptRefusal> {
    let adapter = crate::device::adapter::adapter_for(instance, attempt, surface)
        .await
        .map_err(|error| AttemptRefusal::new(BackendRefusal::NoAdapter, error))?;
    super::device_of(instance, adapter, attempt).await
}
