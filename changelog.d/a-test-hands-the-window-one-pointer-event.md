### Added

- `flui::testing::scenario`: `TestPlatform::pointer` hands the window one pointer event as it is
  written, for what no `Gesture` path reports, and `pointer_left` takes the pointer out of the
  window. `input_regions` reads the regions the window handed the platform, `os_drags` its record of
  drags the operating system takes over, `haptics` its haptic actuator, and `move_to_display` moves
  the window to another display. `Frame::over_popup` answers the transforms of what a frame draws
  over a popup.
