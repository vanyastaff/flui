//! A device an application made and lends the engine (ADR-0554 §6), and what
//! the engine asks of it.

use crate::{
    device::{adapter::MAX_BOUND_RESOURCES, watch::DeviceWatch},
    error::{Error, LimitReduction, Result},
};

/// A GPU device an application made, lent to the engine
/// ([`GpuContext::try_on_host_device`](crate::GpuContext::try_on_host_device)).
///
/// The engine destroys nothing of it and never asks for another in its
/// place: a lost device stays lost until the application hands over the next.
///
/// **What it needs.** No optional feature, and the limits of
/// [`wgpu::Limits::downlevel_webgl2_defaults`], which every desktop device
/// exceeds. On Direct3D 12, which takes the room for them as the device is
/// made, also `max_non_sampler_bindings` of 262 144.
///
/// **What it prefers.** Without `DUAL_SOURCE_BLENDING`,
/// `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`, `TIMESTAMP_QUERY` or a family
/// of block-compressed textures it draws another way or reports less, as it
/// does on an adapter that lacks them. An application that wants them asks
/// for what its adapter offers of them.
#[derive(Debug, Clone)]
pub struct HostDevice {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) watch: DeviceWatch,
    pub(crate) memory_budget: Option<u64>,
    pub(crate) warms_pipelines: bool,
}

impl HostDevice {
    /// `device` and its `queue`, made on `adapter` of `instance`, whose
    /// errors and loss `watch` hears.
    #[must_use]
    pub const fn new(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        watch: DeviceWatch,
    ) -> Self {
        Self {
            instance,
            adapter,
            device,
            queue,
            watch,
            memory_budget: None,
            warms_pipelines: true,
        }
    }

    /// Bounds the engine's GPU memory at `bytes`. The engine counts its own
    /// and cannot see the application's; without this it derives the bound
    /// from the size of what it draws.
    #[must_use]
    pub const fn memory_budget(mut self, bytes: u64) -> Self {
        self.memory_budget = Some(bytes);
        self
    }

    /// Whether the engine builds its pipelines ahead of the frames, on
    /// threads it starts: `true` unless told otherwise. An application that
    /// plans its own loading time turns it off, and each pipeline is then
    /// built by the first frame that draws with it.
    #[must_use]
    pub const fn warm_pipelines(mut self, warms: bool) -> Self {
        self.warms_pipelines = warms;
        self
    }

    /// The device, for work of the application's beside the engine's.
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Refuses a device the engine cannot draw on: a lost one, one whose
    /// handler no longer hears for its watch, and one that lacks a limit,
    /// each of which is named.
    pub(crate) fn check(&self) -> Result<()> {
        if self.watch.is_lost() {
            return Err(Error::DeviceLost);
        }
        if self.watch.is_displaced() {
            return Err(Error::GpuErrorHandlerReplaced);
        }
        let missing = missing_limits(self.adapter.get_info().backend, &self.device.limits());
        if missing.is_empty() {
            Ok(())
        } else {
            Err(Error::HostDeviceLimits { missing })
        }
    }
}

/// The limits a device of `backend` with `limits` has less of than the engine
/// needs: what it draws with on the weakest device it makes itself, a GLES 3.0
/// or WebGL2 one (ADR-0244 §1).
fn missing_limits(backend: wgpu::Backend, limits: &wgpu::Limits) -> Vec<LimitReduction> {
    let mut needed = wgpu::Limits::downlevel_webgl2_defaults();
    // Other backends make no room for bindings ahead.
    needed.max_non_sampler_bindings = if backend == wgpu::Backend::Dx12 {
        MAX_BOUND_RESOURCES
    } else {
        0
    };
    let mut missing = Vec::new();
    needed.check_limits_with_fail_fn(limits, false, |limit, wanted, granted| {
        missing.push(LimitReduction {
            limit,
            wanted,
            granted,
        });
    });
    missing
}

static_assertions::assert_impl_all!(HostDevice: Send);

#[cfg(test)]
mod tests {
    use super::*;

    fn names(missing: &[LimitReduction]) -> Vec<&'static str> {
        missing.iter().map(|missing| missing.limit).collect()
    }

    /// The defaults of wgpu are enough everywhere, WebGL2's off Direct3D 12,
    /// and each limit short of what the engine needs is named.
    #[test]
    fn every_limit_a_host_device_lacks_is_named() {
        use wgpu::Backend::{Dx12, Gl, Metal, Vulkan};

        for backend in [Vulkan, Metal, Dx12, Gl] {
            assert_eq!(missing_limits(backend, &wgpu::Limits::default()), []);
            assert_eq!(
                missing_limits(backend, &wgpu::Limits::downlevel_webgl2_defaults()),
                []
            );
        }
        let short = wgpu::Limits {
            max_texture_dimension_2d: 1024,
            max_bind_groups: 2,
            max_non_sampler_bindings: 1000,
            ..wgpu::Limits::default()
        };
        assert_eq!(
            names(&missing_limits(Vulkan, &short)),
            ["max_texture_dimension_2d", "max_bind_groups"]
        );
        assert_eq!(
            names(&missing_limits(Dx12, &short)),
            [
                "max_texture_dimension_2d",
                "max_bind_groups",
                "max_non_sampler_bindings"
            ]
        );
    }
}
