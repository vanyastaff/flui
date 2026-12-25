### Added

- **`flui-native`**: on Windows a window's first `InputCapabilities` lists the touch screens, pens and touchpads attached as it opens.

### Fixed

- **`flui-native`**: `InputCapabilities::present` follows the devices on Windows and Android, which told only the table of what the host implements. Every host's window now reads it from the registry that names the devices in events, and hears a change right behind the event that brought it.
- **`flui-native`**: a touchpad that X11 or Wayland learns of from its first pinch or swipe is announced to every window of the connection. Only the window under the gesture heard of it.
- **`flui-native`**: a device read as touch and as pen, an Android tablet's digitizer, is present as both. It was present as neither.
