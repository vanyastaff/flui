### Fixed

- **`flui-native`**: a Wayland window at a fractional scale sizes its buffer as `wp_fractional_scale_v1` asks, `surface × numerator / 120` rounded half away from zero in integers, from the surface size the viewport is given; a side of 50 logical pixels at 138/120 was one device pixel short, so the compositor stretched the buffer.
