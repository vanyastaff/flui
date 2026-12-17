### Added

- **`flui-view`**, **`flui-app`**: a window has a background colour, set by
  `WindowHandle::set_background` or `AppConfig::background` and by the theme of `MaterialApp`
  (its colour scheme's surface) and `CupertinoApp` (its resolved scaffold background), and every
  frame clears to it
  ([ADR-0469](/docs/adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)).
  The window source answers it as `WindowSource::scene_background` and runs the hook
  `WindowSource::on_background_change` installs when it changes, after it commits the change.
- **`flui-runtime`**: `PresentationWindow::with_background`, the colour a window opens with.
- **`flui-engine`**: `SlotConfig::may_show_material` (and its field), whether a window slot asks
  its surface for premultiplied alpha; the app runner sets it where the window's material is
  available.
- **`flui-platform`**: `WindowState::backdrop` and `WindowState::with_backdrop` report whether the
  window system draws a material behind the content; every host sets it, Windows and macOS on
  each path that draws one.
- **`flui-native`**: `HeadlessWindowPolicy::opening_material` (and its field), the material a
  headless window opens with.
- **`flui-layer`**: a scene version carries its `SceneBackground` (`Opaque` or
  `Transparent { fallback }`, `for_window`, `opaque_color`, `is_transparent`), set by
  `SceneWriter::set_background` and read by `SceneVersion::background`; a change of it damages
  the whole frame (`FullReason::BackgroundChanged`).
- **`flui-painting`**: `OpaqueColor` (`WHITE`, `BLACK`, `try_new`, `color`), a colour with full
  alpha, and `TranslucentColor`, the error `try_new` refuses any other with.
- **`flui-protocol`**: version 0.50 carries the window state's `backdrop`.

### Changed

- **`flui-engine`**: every clear of a frame, the partial clear and a window's present blit
  included, writes the scene's background instead of white or black, and a window that draws a
  material clears to transparent on a surface the window slot configures with premultiplied
  alpha at attach; on a surface without it the frame clears to the window's colour and logs
  `background_downgraded` once per attached surface. The `testing` feature's `blit_to_surface`
  clears to white, where it cleared to black.
