### Fixed

- **Windows**: F13 to F24, the media, volume, browser and launch keys, and the other keys that type
  nothing are named (`NamedKey::F13`, `NamedKey::MediaPlayPause`), so a shortcut on one fires.
- **Windows**: a Control or Alt chord on a punctuation key is named by the keyboard layout, as on X11
  and Wayland: `Ctrl++` on a German layout is "+", not the "=" of a US one, and `Ctrl+Shift+=` on a US
  layout is "+".
- **Windows**: a fullscreen window covers its monitor again after the monitor's resolution changes, also
  while the window is minimized; it kept its old size before.
- **Windows**: `WindowCommand::Activate` takes a minimized window out of the taskbar.
- **Windows**: `CursorIcon::Help` shows the system's help cursor instead of the arrow.
- **Windows**: Print Screen is a press and a release; Windows tells the release alone, so a shortcut on
  the key never fired.
