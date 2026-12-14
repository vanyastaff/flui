### Fixed

- A panic in the `tracing` subscriber or in the wake an owner gives `GpuContext::on_device_lost` no longer unwinds through wgpu's device-lost or uncaptured-error callback in `flui-engine`: both run contained, and the device is marked lost before either, so a frame after the loss still answers `Error::DeviceLost`.
