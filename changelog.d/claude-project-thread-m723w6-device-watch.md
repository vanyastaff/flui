### Added

- **`flui-engine`**: the engine draws on a `wgpu` device an application made
  (`GpuContext::try_on_host_device`, `HostDevice`), and `replace_host_device` hands it the next one after
  a loss. The device's error handler and device-lost callback stay the application's: `DeviceWatch::install`
  sets them and the engine hears through them, or an application with handlers of its own passes on what they
  hear with `DeviceWatch::takes` and `DeviceWatch::lost`. A refused submission and a lost device are found
  without either. `Error::HostDeviceLimits` names every limit a device lacks.

### Changed

- **`flui-engine`**: `RasterBackend::device_request_refusal` answers why a backend requests no device, in place
  of `can_request_devices`, so an executor on a lent device says that the application replaces it.
