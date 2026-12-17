//! The engine's integration suite, through the public API.

#[cfg(not(target_arch = "wasm32"))]
mod device_report;
mod executor;
#[cfg(not(target_arch = "wasm32"))]
mod parallel_encoding;
#[cfg(not(target_arch = "wasm32"))]
mod raster_thread;
mod retained_version;
#[cfg(not(target_arch = "wasm32"))]
mod scene3d_instancing;
mod tracks;
mod window_slots;
