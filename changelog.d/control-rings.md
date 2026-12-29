### Added

- `CustomPaintContext::device_pixel_ratio` in `flui-rendering`: how many device pixels one logical pixel is where the painting is shown.

### Changed

- `CustomPaintContext::without_text` takes the `DevicePixelRatio` its painter reads.

### Fixed

- The rings of `Chip`, `FilterChip`, `Checkbox` and `Switch` in `flui-material` are a whole number of device pixels wide, so a one-pixel ring is even on every side at a ratio of 1.25 or 1.5, and a `side` of `ChipThemeData` or `CheckboxThemeData` stands where its `stroke_align` puts it.
