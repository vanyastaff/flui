### Changed

- **`flui-engine`**: an `Error` names why no device stands. `Error::GpuUnavailable` is gone: a
  device domain that is closing answers `Error::DeviceClosing`, one that is lost `Error::DeviceLost`,
  and a lost device that no new one replaced `Error::DeviceRequestRefused { cause }`, whose
  `DeviceRequestRefusal` says the backend replaces devices instead of requesting them (the web), the
  request tickets are spent, the driver did not answer in time, or no request waits under the
  ticket. Each still settles its frame `FrameStatus::DeviceLost`.
- **`flui-engine`**: `Error::GpuProgress { source }` is `Error::CannotWait`: a readback that waited
  on a backend that cannot block, which settles a frame `FrameStatus::Failed`. The public API no
  longer names `wgpu::PollError`.
