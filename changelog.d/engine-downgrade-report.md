### Added

- **`flui-engine`**: `GpuDevice::report` and `GpuContext::device_report` return a `DeviceReport`
  for the device the probe chose: its `GpuBackend`, the adapter's name, its `AdapterKind`
  (`Discrete`, `Integrated`, `Virtual`, `Software`, `Unknown`; WARP, lavapipe and llvmpipe are
  `Software`) and a `LimitReduction` for each device limit the adapter offers less of than the
  engine asks for. The probe's `gpu_probe` log carries the same fields.
- **`flui-engine`**, **`flui-app`**, **`flui`**: `BackendRefusal` (`NoAdapter`,
  `SurfaceUnsupported`, `DeviceRefused`), the step at which a backend refused the renderer.

### Changed

- **`flui-engine`**, **`flui-app`**, **`flui`**: `BackendFailure::reason` is a `BackendRefusal`
  instead of a string; wgpu's text for the failure is in the new `BackendFailure::detail`.
