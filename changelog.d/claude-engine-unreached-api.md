### Removed

- **`flui-engine`**: a public type has one module path. `DeviceHealth`, `DeviceRequestId`,
  `DeviceRetryStats`, `DeviceSnapshot` and `DeviceWaker` are in `device`, no longer in `executor` as
  well; `SurfaceState` is in `surface`, and `FontReset` in `executor`. What the crate root names stays
  there.
- **`flui-engine`**: `SnapshotPixels::to_rgba8_srgb`, a copy of
  `flui_runtime::snapshot::WindowSnapshotPixels::to_rgba8_srgb` that nothing called, and
  `SnapshotTicket::raw` and `SnapshotTicket::get`: a ticket is compared, not counted.
