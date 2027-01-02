### Fixed

- **`flui-native`**: Windows 11 DRR `CompositorBoost` now schedules its 120 ms idle settle deadline
  unconditionally, guards duplicate `WM_ENTERSIZEMOVE`, and releases its hold on `WindowContext::retire`.
- **`flui-native`**: Shared haptics `Mailbox` now queues multiple window cancellations instead of
  overwriting a single slot; `OwnerPost` now knocks on `ModalWake` so forwarded single-instance
  launches wake idle OLE drag loops.
- **`flui-native`**: Hardened unwind paths in `fullscreen.rs` (`limits_waived` RAII guard),
  `accessibility/windows.rs` (`Adapter` RAII guard), and `drag/windows.rs` (contained `tracing::warn!`
  and drops before `on_end`), zero-initialized empty `HGLOBAL` drag allocations (`GMEM_ZEROINIT`),
  and rejected malformed `CF_HDROP` headers with `pFiles < DROPFILES_LEN`.
- **`flui-system`**: `Dismisser` now records early `DISMISS` arrivals before `Show` to close the
  modal file-dialog cancellation race.
- **`flui-video`**: Ignored stale `MF_MEDIA_ENGINE_EVENT_SEEKED` events while a newer seek is in
  flight (`!self.is_seeking()`) and cached `mfplat.dll` resolution in a `OnceLock` so repeated
  `Library::begin()` calls no longer leak `HMODULE` refcounts.
