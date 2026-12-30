### Changed

- **Android and iOS**: until a page names them with an `AnnotatedRegion<SystemUiOverlayStyle>`, the clock and
  Android's navigation buttons are dark or light by the colour the window's frames clear to, which
  `MaterialApp` and `CupertinoApp` take from their theme. Android drew them by a fixed theme and iOS by the
  system's. An application that paints a dark page of its own without either says so with
  `AppConfig::background`, which is white by default.
- **Android**: a window opened after another starts with none of the icons the other's pages asked for.

### Fixed

- **`flui build` for Android**: the application has no action bar. The system's default theme gave it one,
  unseen, whose title a screen reader found beside the application's own nodes.
