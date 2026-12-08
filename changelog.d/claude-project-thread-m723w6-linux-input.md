### Fixed

- **`flui-native`**: the native Wayland host reports outgoing drags as `Availability::Native`, since it starts drag sessions through `wl_data_device`; it reported them `Unavailable`.
