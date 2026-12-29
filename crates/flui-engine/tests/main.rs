//! The engine's integration suite, through the public API.

mod executor;
#[cfg(not(target_arch = "wasm32"))]
mod host_device;
#[cfg(not(target_arch = "wasm32"))]
mod parallel_encoding;
#[cfg(not(target_arch = "wasm32"))]
mod raster_model;
#[cfg(not(target_arch = "wasm32"))]
mod raster_schedules;
#[cfg(not(target_arch = "wasm32"))]
mod raster_thread;
mod retained_version;
#[cfg(not(target_arch = "wasm32"))]
mod scene3d_instancing;
mod thin_shape_coverage;
mod tracks;
#[cfg(target_os = "linux")]
mod window_present;
mod window_slots;
mod window_snapshot;
