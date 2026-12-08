### Fixed

- **`flui-native`**: the native Wayland host holds each tablet its seats announce until the compositor removes it, so a pen comes into proximity on wlroots compositors (sway), which send a tool's `proximity_in` only to a client that still holds the tool's tablet; the host let every tablet go as it was announced, and no pen reached a window there.

### Added

- **`flui-native`**: the `testing` kit's scripted Wayland compositor offers `zwp_tablet_manager_v2` (`Offer::tablet`) with one pen per tablet seat and plays it (`Step::PenIn`, `PenMotion`, `PenDown`, `PenUp`, `PenOut`), counting the tablet seats asked for (`Heard::tablet_seats`); `wayland_scripted_pen` is the native Wayland host's first recording of a pen.
