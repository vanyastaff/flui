### Added

- **`flui-view`**, **`flui-app`**: a window has a background colour, set by
  `WindowHandle::set_background` or `AppConfig::background` and by the theme of `MaterialApp`
  (its colour scheme's surface) and `CupertinoApp` (its scaffold background), and every frame
  clears to it
  ([ADR-0469](/docs/adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)).
- **`flui-platform`**: `WindowState::backdrop` reports whether the window system draws a material
  behind the content; every host sets it, Windows and macOS on each path that draws one.
- **`flui-layer`**: a scene version carries its `SceneBackground` (`Opaque` or
  `Transparent { fallback }`), set by `SceneWriter::set_background`; a change of it damages the
  whole frame (`FullReason::BackgroundChanged`).
- **`flui-painting`**: `OpaqueColor`, a colour with full alpha, refused otherwise by `try_new`.
- **`flui-protocol`**: version 0.49 carries the window state's `backdrop`.

### Changed

- **`flui-engine`**: every clear of a frame, the partial clear and the present blits included,
  writes the scene's background instead of white or black, and a window that draws a material
  clears to transparent on a surface the window slot configures with premultiplied alpha at
  attach; on a surface without it the frame clears to the window's colour and logs
  `background_downgraded` once.
