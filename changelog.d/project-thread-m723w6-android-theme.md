### Changed

- **Android and iOS**: the clock and Android's navigation buttons are drawn dark or light by the colour the
  window's frames clear to, which `MaterialApp` and `CupertinoApp` take from their theme, until a page names
  them with an `AnnotatedRegion<SystemUiOverlayStyle>`. They followed the system's theme, and were dark on
  the dark theme of an application. Before Android 15 the bars are clear, so the content is seen under
  them, with a scrim behind the navigation buttons.

### Fixed

- **`flui build` for Android**: the application has no action bar. The system's default theme gave it one,
  unseen, whose title a screen reader found beside the application's own nodes.
