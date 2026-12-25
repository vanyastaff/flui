### Added

- **`flui-app`**: `AppConfig::icon` gives every window of the application a picture in its title bar, the taskbar and the window switcher on Windows, X11 and the Wayland compositors with `xdg-toplevel-icon`; `decode_window_icon` (feature `images`) makes one of an `.ico` file, whose small sizes are shown as drawn, or of one PNG, JPEG or GIF, from which each host draws the sizes its window system shows. The gallery and the examples `notes`, `navigation`, `two_windows` and `native_window` show FLUI's icon, so the last four now need the feature `images`.
- **`flui-view`**: `WindowHandle::set_icon` changes the icon of one window, or gives back the application's own.
- **`flui-platform`**: `WindowIcon` and `IconImage`, `WindowOptions::icon`, `WindowCommand::SetIcon` and the capability `sets_icon`.
- **`flui-native`**: a Windows window without an icon of its own shows the first icon of its executable instead of the system's default.
- **`flui-painting`**: `Image::srgb8_pixels` answers a decoded image as eight-bit sRGB.

### Changed

- **`flui-protocol`**: version 0.53 records whether a window can show an icon of its own.
