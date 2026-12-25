### Added

- `WindowAccessibility::title_changed` in `flui-native`: the X11 and Wayland hosts tell the bridge their window's title, at its opening and at each change.

### Fixed

- A screen reader on Linux says a window's title when the window takes the keyboard. The AT-SPI tree's root had no name, so Orca said "frame" alone; it now carries the title unless the application labels the root itself.
