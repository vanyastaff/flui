//! The GPU device the engine draws on: which backend and adapter it asks for,
//! the probe that tries them and its report of the device it chose, the
//! domain that admits and retires work against the device, the record of the
//! errors a frame's work raised on it, the worker that requests it off the
//! executor's thread, and the timestamps that time a frame on it.

pub(crate) mod adapter;
pub(crate) mod backend;
pub(crate) mod domain;
pub(crate) mod error_scopes;
pub(crate) mod frame_errors;
pub(crate) mod probe;
pub(crate) mod report;
pub(crate) mod timestamps;
#[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
pub(crate) mod tracy;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod worker;

pub use crate::executor::{
    DeviceHealth, DeviceRequestId, DeviceRetryStats, DeviceSnapshot, DeviceWaker,
};
pub use crate::gpu_context::GpuInit;
pub use backend::{BackendFailure, BackendRefusal, GpuBackend};
pub use probe::{DeviceProbe, GpuDevice};
pub use report::{AdapterKind, DeviceReport, LimitReduction};
