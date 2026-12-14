### Changed

- **`flui-engine`**: `RasterSender::device()` returns a `DeviceSnapshot` (`flui_engine::device`)
  read under one lock: the device's health, its `retry_at`, the served `retries` and the
  `painter_epoch`. It replaces `RasterSender::device_health`, `device_retry_at`,
  `device_retry_stats` and `painter_epoch`, so two of those values can no longer come from two
  executor turns.
