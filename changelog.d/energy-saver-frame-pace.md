### Added

- **`flui-platform`**: `SystemPreferences::energy_saver` says whether the machine saves energy: the energy
  or battery saver of Windows, the power-saver profile of a Linux desktop, the Low Power Mode of macOS and iOS,
  the Battery Saver of Android.
- **`flui-platform`**: `FrameRequest::interval` is the time to the window's next frame where its host shows each
  for several refreshes.

### Changed

- **`flui-native`**: while the machine saves energy, a window on Windows, macOS, Wayland and X11 shows each frame for as many
  refreshes as leave 60 a second or more: every second one of a 120 or 144 Hz display
  ([ADR-0518](/docs/adr/ADR-0518-on-a-machine-that-saves-energy-a-frame-is-shown-for-several-refreshes-and-the-host-tells-their-interval.md)).
- **`flui-runtime`**: `UiRuntime::frame_interval` and `OwnerHost::presentation_frame_interval` replace `refresh_interval`
  and `presentation_refresh_interval`: the time from one frame of the window to the next, which the deadline of a haptic,
  the resampling of a pointer and the jank statistics go by.
