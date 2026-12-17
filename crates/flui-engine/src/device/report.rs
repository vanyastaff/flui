//! What the device the probe chose draws on: its backend, its adapter, what
//! kind of adapter that is, and the limits the adapter lowered from those the
//! engine asks for.
//!
//! The report is read from the adapter each time it is asked for, so a
//! device a rebuild put in place reports its own adapter.

use std::fmt;

use crate::device::{
    adapter::{GpuCapabilities, negotiated_limits},
    backend::{Attempt, GpuBackend},
};

/// What kind of adapter a device runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AdapterKind {
    /// A GPU with memory of its own.
    Discrete,
    /// A GPU that shares the CPU's memory.
    Integrated,
    /// A GPU a hypervisor or a remote session hands the system.
    Virtual,
    /// A rasterizer on the CPU: WARP, and a Vulkan or GL driver that says it
    /// draws on the CPU, such as Mesa's lavapipe and llvmpipe.
    Software,
    /// The driver does not say, as a browser's WebGPU and many GL drivers do
    /// not.
    Unknown,
}

impl AdapterKind {
    /// The kind of an adapter the driver describes as `device_type`, asked
    /// for as the software adapter when `software` is set (WARP).
    pub(crate) fn of(software: bool, device_type: wgpu::DeviceType) -> Self {
        if software {
            return Self::Software;
        }
        match device_type {
            wgpu::DeviceType::DiscreteGpu => Self::Discrete,
            wgpu::DeviceType::IntegratedGpu => Self::Integrated,
            wgpu::DeviceType::VirtualGpu => Self::Virtual,
            wgpu::DeviceType::Cpu => Self::Software,
            wgpu::DeviceType::Other => Self::Unknown,
        }
    }
}

impl fmt::Display for AdapterKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Discrete => "discrete",
            Self::Integrated => "integrated",
            Self::Virtual => "virtual",
            Self::Software => "software",
            Self::Unknown => "unknown kind",
        })
    }
}

/// One device limit the adapter offers less of than the engine asks for:
/// the device gets the adapter's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LimitReduction {
    /// The limit, by the name of its `wgpu::Limits` field.
    pub limit: &'static str,
    /// What the engine asks for.
    pub wanted: u64,
    /// What the adapter offers, and the device gets: lower than
    /// [`wanted`](Self::wanted) for a maximum, higher for an alignment.
    pub granted: u64,
}

impl fmt::Display for LimitReduction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {} (wanted {})",
            self.limit, self.granted, self.wanted
        )
    }
}

/// The device the renderer draws on, as the host reads it: the backend the
/// probe chose, the adapter under it and the limits that adapter lowered.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DeviceReport {
    /// The backend the probe chose.
    pub backend: GpuBackend,
    /// The adapter's name, as its driver gives it.
    pub adapter: String,
    /// What kind of adapter it is.
    pub kind: AdapterKind,
    /// Each limit the adapter lowered from what the engine asks for, in the
    /// order of `wgpu::Limits`' fields; empty when it offers every one.
    pub reduced_limits: Vec<LimitReduction>,
}

impl DeviceReport {
    /// The report of `adapter`, which `attempt` asked for.
    pub(crate) fn of(attempt: Attempt, adapter: &wgpu::Adapter) -> Self {
        let info = adapter.get_info();
        Self {
            backend: attempt.backend,
            adapter: info.name,
            kind: AdapterKind::of(attempt.software, info.device_type),
            reduced_limits: negotiated_limits(&GpuCapabilities::detect(adapter)).reduced,
        }
    }
}

impl fmt::Display for DeviceReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} on {} ({})",
            self.backend, self.adapter, self.kind
        )?;
        let mut reductions = self.reduced_limits.iter();
        if let Some(first) = reductions.next() {
            write!(formatter, ", lowered limits: {first}")?;
            for reduction in reductions {
                write!(formatter, ", {reduction}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{AdapterKind, LimitReduction};
    use crate::device::adapter::{GpuCapabilities, negotiated_limits};

    /// The report names exactly the limits the device request lowered to
    /// the adapter's, with what was wanted and what the device got; an
    /// adapter that offers every limit lowers none, and the 2D texture size,
    /// which the request takes from the adapter, is never one of them.
    #[test]
    fn the_report_names_each_limit_the_adapter_lowered() {
        let desktop = wgpu::Limits::default();
        let rows: [(&str, wgpu::Features, wgpu::Limits, &[LimitReduction]); 5] = [
            (
                "the desktop default",
                wgpu::Features::empty(),
                desktop.clone(),
                &[],
            ),
            (
                "more than the default",
                wgpu::Features::empty(),
                wgpu::Limits {
                    max_texture_dimension_2d: 32_768,
                    max_storage_buffers_per_shader_stage: 16,
                    ..desktop.clone()
                },
                &[],
            ),
            (
                "a smaller texture, no storage, fewer varyings, a coarser alignment",
                wgpu::Features::empty(),
                wgpu::Limits {
                    max_texture_dimension_2d: 4096,
                    max_storage_buffers_per_shader_stage: 0,
                    max_inter_stage_shader_variables: 15,
                    min_uniform_buffer_offset_alignment: 512,
                    ..desktop.clone()
                },
                &[
                    LimitReduction {
                        limit: "max_storage_buffers_per_shader_stage",
                        wanted: 8,
                        granted: 0,
                    },
                    LimitReduction {
                        limit: "max_inter_stage_shader_variables",
                        wanted: 16,
                        granted: 15,
                    },
                    LimitReduction {
                        limit: "min_uniform_buffer_offset_alignment",
                        wanted: 256,
                        granted: 512,
                    },
                ],
            ),
            (
                "immediates below the 128 bytes asked for",
                wgpu::Features::IMMEDIATES,
                wgpu::Limits {
                    max_immediate_size: 64,
                    ..desktop.clone()
                },
                &[LimitReduction {
                    limit: "max_immediate_size",
                    wanted: 128,
                    granted: 64,
                }],
            ),
            (
                "no immediates asked for without the feature",
                wgpu::Features::empty(),
                wgpu::Limits {
                    max_immediate_size: 0,
                    ..desktop
                },
                &[],
            ),
        ];
        for (name, features, limits, expected) in rows {
            let negotiated = negotiated_limits(&GpuCapabilities {
                features,
                limits: limits.clone(),
            });
            assert_eq!(negotiated.reduced, expected, "{name}");
            // The device is never asked for more than the adapter offers.
            assert!(negotiated.required.check_limits(&limits), "{name}");
        }
    }

    /// The kind follows the driver's device type, and an adapter the probe
    /// asked for as the software one (WARP) is software whatever the driver
    /// says; a Vulkan or GL driver on the CPU (lavapipe, llvmpipe) says `Cpu`.
    #[test]
    fn the_adapter_kind_follows_the_driver_and_the_software_attempt() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other, VirtualGpu};

        let rows = [
            (false, DiscreteGpu, AdapterKind::Discrete),
            (false, IntegratedGpu, AdapterKind::Integrated),
            (false, VirtualGpu, AdapterKind::Virtual),
            (false, Cpu, AdapterKind::Software),
            (false, Other, AdapterKind::Unknown),
            (true, Cpu, AdapterKind::Software),
            (true, Other, AdapterKind::Software),
            (true, DiscreteGpu, AdapterKind::Software),
        ];
        for (software, device_type, kind) in rows {
            assert_eq!(
                AdapterKind::of(software, device_type),
                kind,
                "{software} {device_type:?}"
            );
        }
    }
}
