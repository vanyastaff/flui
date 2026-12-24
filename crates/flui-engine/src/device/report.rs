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
    pub(crate) fn from_device_type(software: bool, device_type: wgpu::DeviceType) -> Self {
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
    /// The report of `adapter`, which answered `attempt`.
    pub(crate) fn from_adapter(attempt: Attempt, adapter: &wgpu::Adapter) -> Self {
        let info = adapter.get_info();
        Self::from_answer(
            attempt,
            info.name,
            info.device_type,
            &GpuCapabilities::detect(adapter),
        )
    }

    /// The report of an adapter named `adapter`, of `device_type` and with
    /// `capabilities`, which answered `attempt`.
    ///
    /// The backend is the adapter's, not the attempt's: an attempt for
    /// hardware Direct3D 12 that only WARP answered (a machine without a
    /// WDDM driver, where wgpu still offers its CPU adapter) draws on WARP.
    fn from_answer(
        attempt: Attempt,
        adapter: String,
        device_type: wgpu::DeviceType,
        capabilities: &GpuCapabilities,
    ) -> Self {
        let backend = match (attempt.backend, device_type) {
            (GpuBackend::Dx12, wgpu::DeviceType::Cpu) => GpuBackend::Dx12Warp,
            (backend, _) => backend,
        };
        Self {
            backend,
            adapter,
            kind: AdapterKind::from_device_type(attempt.software, device_type),
            reduced_limits: negotiated_limits(capabilities).reduced,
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
    use super::{AdapterKind, DeviceReport, LimitReduction};
    use crate::device::adapter::{GpuCapabilities, negotiated_limits};
    use crate::device::backend::GpuBackend;

    /// The report names exactly the limits the device request lowered to
    /// the adapter's, with what was wanted and what the device got; an
    /// adapter that offers every limit lowers none, and the 2D texture size,
    /// which the request takes from the adapter, is never one of them.
    #[test]
    fn the_report_names_each_limit_the_adapter_lowered() {
        let desktop = wgpu::Limits::default();
        let rows: [(&str, wgpu::Features, wgpu::Limits, &[LimitReduction], u32); 5] = [
            (
                "the desktop default",
                wgpu::Features::empty(),
                desktop.clone(),
                &[],
                8192,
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
                // The largest surface, not the adapter's 32 768.
                16_384,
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
                4096,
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
                8192,
            ),
            (
                "no immediates asked for without the feature",
                wgpu::Features::empty(),
                wgpu::Limits {
                    max_immediate_size: 0,
                    ..desktop
                },
                &[],
                8192,
            ),
        ];
        for (name, features, limits, expected, texture) in rows {
            let negotiated = negotiated_limits(&GpuCapabilities {
                backend: wgpu::Backend::Noop,
                features,
                limits: limits.clone(),
            });
            assert_eq!(negotiated.reduced, expected, "{name}");
            // The device is never asked for more than the adapter offers.
            assert!(negotiated.required.check_limits(&limits), "{name}");
            assert_eq!(
                negotiated.required.max_texture_dimension_2d, texture,
                "{name}"
            );
        }
    }

    /// The report takes the backend from the adapter that answered, so a
    /// hardware Direct3D 12 attempt that only WARP answered reports WARP, and
    /// its reduced limits are the answering adapter's.
    #[test]
    fn the_report_names_the_backend_and_limits_of_the_adapter_that_answered() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu};

        let [dx12, warp] = crate::device::backend::Family::Windows.order() else {
            panic!("Windows tries hardware Direct3D 12, then WARP");
        };
        let [vulkan, _gl] = crate::device::backend::Family::Vulkan.order() else {
            panic!("Linux tries Vulkan, then GL");
        };
        let lowered = GpuCapabilities {
            backend: wgpu::Backend::Noop,
            features: wgpu::Features::empty(),
            limits: wgpu::Limits {
                max_inter_stage_shader_variables: 15,
                ..wgpu::Limits::default()
            },
        };
        let varyings = [LimitReduction {
            limit: "max_inter_stage_shader_variables",
            wanted: 16,
            granted: 15,
        }];
        let rows = [
            (*dx12, DiscreteGpu, GpuBackend::Dx12, AdapterKind::Discrete),
            (*dx12, Cpu, GpuBackend::Dx12Warp, AdapterKind::Software),
            (*warp, Cpu, GpuBackend::Dx12Warp, AdapterKind::Software),
            (*vulkan, Cpu, GpuBackend::Vulkan, AdapterKind::Software),
            (
                *vulkan,
                DiscreteGpu,
                GpuBackend::Vulkan,
                AdapterKind::Discrete,
            ),
        ];
        for (attempt, device_type, backend, kind) in rows {
            let report =
                DeviceReport::from_answer(attempt, "adapter".to_owned(), device_type, &lowered);
            assert_eq!(
                report,
                DeviceReport {
                    backend,
                    adapter: "adapter".to_owned(),
                    kind,
                    reduced_limits: varyings.to_vec(),
                },
                "{attempt:?} {device_type:?}"
            );
        }
    }

    /// A report reads as its backend, adapter and kind, then every lowered
    /// limit with what the device got and what was wanted.
    #[test]
    fn a_report_reads_as_its_backend_adapter_kind_and_every_lowered_limit() {
        let reduction = |limit, wanted, granted| LimitReduction {
            limit,
            wanted,
            granted,
        };
        let report = |kind, reduced_limits| DeviceReport {
            backend: GpuBackend::Vulkan,
            adapter: "llvmpipe".to_owned(),
            kind,
            reduced_limits,
        };
        let rows = [
            (
                report(AdapterKind::Software, Vec::new()),
                "Vulkan on llvmpipe (software)",
            ),
            (
                report(
                    AdapterKind::Discrete,
                    vec![reduction("max_inter_stage_shader_variables", 16, 15)],
                ),
                "Vulkan on llvmpipe (discrete), lowered limits: \
                 max_inter_stage_shader_variables 15 (wanted 16)",
            ),
            (
                report(
                    AdapterKind::Unknown,
                    vec![
                        reduction("max_storage_buffers_per_shader_stage", 8, 0),
                        reduction("min_uniform_buffer_offset_alignment", 256, 512),
                        reduction("max_immediate_size", 128, 64),
                    ],
                ),
                "Vulkan on llvmpipe (unknown kind), lowered limits: \
                 max_storage_buffers_per_shader_stage 0 (wanted 8), \
                 min_uniform_buffer_offset_alignment 512 (wanted 256), \
                 max_immediate_size 64 (wanted 128)",
            ),
            (
                report(AdapterKind::Integrated, Vec::new()),
                "Vulkan on llvmpipe (integrated)",
            ),
            (
                report(AdapterKind::Virtual, Vec::new()),
                "Vulkan on llvmpipe (virtual)",
            ),
        ];
        for (report, text) in rows {
            assert_eq!(report.to_string(), text);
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
                AdapterKind::from_device_type(software, device_type),
                kind,
                "{software} {device_type:?}"
            );
        }
    }
}
