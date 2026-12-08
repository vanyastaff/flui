### Fixed

- **`flui-native`**: a Wayland window at a fractional scale sizes its buffer as `wp_fractional_scale_v1` asks, `logical × numerator / 120` rounded half away from zero in integers; a side of 50 logical pixels at 138/120 was one device pixel short, so the compositor stretched the buffer.
