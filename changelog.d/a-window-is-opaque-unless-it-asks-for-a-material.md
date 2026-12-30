### Added

- `AppConfig::window_material` and `WindowOptions::material` open windows on the system's material (`WindowMaterial::System`: Mica on Windows 11, the window background's material on macOS), from the first frame on.

### Changed

- **Breaking:** a window on Windows 11 opens opaque, in the colour of `AppConfig::background` or its theme, as on every other system. It opened on Mica, which an application that draws in colours of its own cannot read its text on. `AppConfig::window_material(WindowMaterial::System)` asks for it, and the text of an opaque window takes the stripes of an LCD display.

### Fixed

- Windows 11: a window on Mica shows it over its whole area. A white rectangle as large as the window was at opening lay over it.
- Windows: what a window grew by before its frame came, and what is under a `NativeView` that has painted nothing, is in the window's own colour. On macOS the second is too.
