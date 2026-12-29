### Added

- The widget `Fullscreen` gives a page the whole display while it is shown, and `HoldOrientation` keeps
  the screen upright, on its side or as it is. Left by Back, by an error or by a page that covers it, a
  page leaves neither behind. `WindowHandle::enter_fullscreen` and `WindowHandle::hold_orientation` are
  the same without a widget
  ([ADR-0567](/docs/adr/ADR-0567-a-page-asks-for-the-phones-screen-while-it-is-shown-and-fullscreen-is-one-word-everywhere.md)).
- `WindowMode::Fullscreen` works on Android and iOS, where it hides the system's bars:
  `AppConfig::mode` and `WindowHandle::set_mode` are the same on a phone as on a desktop.
- `[app] orientation = "portrait"` or `"landscape"` in `flui.toml` is the way up an application starts,
  written into the Android manifest, the iPhone's property list and the web manifest.
- Android's navigation bar has icons of its own: `AnnotatedRegion<SystemUiOverlayStyle>` is read at the
  bottom edge too.

### Changed

- `PlatformSystemChrome::set_overlay_style` takes the bar, a `SystemBar`, before its style.

### Fixed

- A page that asked a browser for fullscreen and left before the browser answered no longer stays
  fullscreen.
