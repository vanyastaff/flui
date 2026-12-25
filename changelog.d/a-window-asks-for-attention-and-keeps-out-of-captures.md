### Added

- `WindowHandle::request_attention` points the user at a window without taking the focus, once or
  until it is seen, and takes the request back: the taskbar button flashes on Windows, the Dock
  icon bounces on macOS, the window manager marks the window on X11 and the compositor on Wayland.
  `WindowCapabilities::requests_attention` says where it can.
- `AppConfig::excluded_from_capture`, `WindowOptions::excluded_from_capture` and
  `WindowHandle::exclude_from_capture` keep a window out of screenshots, recordings and shared
  screens on Windows, on macOS before 15 and on Android.
  `WindowCapabilities::excludes_from_capture` is an absence where the running system shows every
  window in some capture, as macOS does from 15 on.
