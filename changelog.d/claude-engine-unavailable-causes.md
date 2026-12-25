### Changed

- **`flui-engine`**: an `Error` names why no device stands. `Error::GpuUnavailable` is gone: a lost
  device refuses a frame with `Error::DeviceLost`, and a lost device that no new one replaced is
  `Error::DeviceRequestRefused { cause }`, whose `DeviceRequestRefusal` says the backend replaces
  devices instead of requesting them (the web), the request tickets are spent, the driver did not
  answer in time, or no request waits under the ticket. The host reads the second with
  `RasterSender::take_device_failure`.
- **`flui-engine`**: `Error::GpuProgress { source }` is `Error::CannotWait`: a headless readback
  asked a backend that cannot block (WebGPU) to wait. The public API no longer names
  `wgpu::PollError`.
