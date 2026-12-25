### Added

- **`flui-app`**, **`flui`**: `AppHandle::device_report` returns the `DeviceReport` of the GPU
  device the application's windows draw on, from any thread: its `GpuBackend`, the adapter's
  name, its `AdapterKind` (`Discrete`, `Integrated`, `Virtual`, `Software`, `Unknown`; WARP,
  lavapipe and llvmpipe are `Software`) and a `LimitReduction` for each device limit the adapter
  offers less of than the engine asks for. It is `None` while the device is lost and names the
  adapter a rebuild answered on once it is back. `DeviceReport`, `AdapterKind` and
  `LimitReduction` are re-exported.
- **`flui-engine`**: `GpuDevice::report`, `GpuContext::device_report`,
  `RasterBackend::device_report` and `RasterSender::device_report_reader` with its
  `DeviceReportReader`. A hardware Direct3D 12 attempt that only WARP answers reports
  `Dx12Warp`. The probe's `gpu_probe` log carries the same fields.
- **`flui-engine`**, **`flui-app`**, **`flui`**: `BackendRefusal` (`NoAdapter`,
  `SurfaceUnsupported`, `DeviceRefused`), the step at which a backend refused the renderer.

### Changed

- **`flui-engine`**, **`flui-app`**, **`flui`**: `BackendFailure::reason` is a `BackendRefusal`
  instead of a string; wgpu's text for the failure is in the new `BackendFailure::detail`.
