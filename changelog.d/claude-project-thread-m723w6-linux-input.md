### Fixed

- **`flui-native`**: the native Wayland host reports outgoing drags as `Availability::Native`, where the compositor offers `wl_data_device_manager` at version 3, since it starts drag sessions through it; it reported them `Unavailable`.
