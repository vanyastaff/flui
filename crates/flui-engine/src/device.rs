//! The GPU device the engine draws on: which backend and adapter it asks for,
//! the probe that tries them and its report of the device it chose, the
//! domain that admits and retires work against the device, the record of the
//! errors a frame's work raised on it, the worker that requests it off the
//! executor's thread, and the timestamps that time a frame on it.

pub(crate) mod adapter;
pub(crate) mod backend;
pub(crate) mod built_once;
#[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
pub(crate) mod bytecode;
pub(crate) mod clear;
pub(crate) mod color;
pub(crate) mod debug_group;
pub(crate) mod domain;
pub(crate) mod encode_worker;
pub(crate) mod encoder;
pub(crate) mod error_scopes;
pub(crate) mod frame_errors;
pub(crate) mod host_device;
pub(crate) mod phases;
pub(crate) mod pipeline_descriptor;
pub(crate) mod pipeline_device;
pub(crate) mod pipeline_table;
pub(crate) mod readback;
pub(crate) mod recipe;
pub(crate) mod render_target;
pub(crate) mod report;
pub(crate) mod request;
pub(crate) mod samples;
pub(crate) mod shader;
pub(crate) mod slot;
pub(crate) mod timestamps;
#[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
pub(crate) mod tracy;
pub(crate) mod watch;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod worker;

pub(crate) use render_target::RenderTarget;

pub use crate::error::LimitReduction;
pub use crate::gpu_context::GpuInit;
pub use crate::gpu_context::probe::DeviceProbe;
#[cfg(not(target_arch = "wasm32"))]
pub use crate::gpu_context::probe::{
    DriverAnswer, DriverStep, ProbeWorker, ProbedDevice, SurfaceStep, WorkerRun,
};
pub use backend::{BackendFailure, BackendRefusal, GpuBackend};
pub use host_device::HostDevice;
pub use recipe::GpuDevice;
pub use report::{AdapterKind, DeviceReport};
pub use request::{DeviceHealth, DeviceRequestId, DeviceRetryStats, DeviceSnapshot, DeviceWaker};
pub use watch::DeviceWatch;
