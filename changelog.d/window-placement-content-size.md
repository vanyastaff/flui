### Changed

- `WindowState::normal_geometry` is a `NormalGeometry`: the outer rectangle a window returns to
  (`outer()`) and the content size it has there (`content_size()`), measured together in normal mode.
  A maximized or fullscreen window has another frame than a normal one, so its own sizes do not say
  how large the content will be.
- `WindowOptions::size` and `position` are the window's in normal mode, whatever `mode` it opens in:
  a window that opens maximized or fullscreen returns to them.
- Agent protocol 0.58: a recorded window state carries `normal_content_size` beside
  `normal_geometry`. A recording without it reads the rectangle as all content.

### Removed

- `WindowOptions::normal_geometry`. Give `size` and `position` instead: the host adds the frame its
  window has, which a caller cannot know before the window exists.

### Fixed

- An application that remembers its placement (`AppConfig::restore_placement`) and is closed
  maximized or fullscreen keeps the size its window returns to. It changed with every start, by the
  height of the title bar and the borders: smaller on Windows and X11, larger after fullscreen on
  macOS.
- A maximized or fullscreen Wayland window says the size it returns to; its placement stored the
  maximized size as the normal one.
- An X11 window opened maximized or fullscreen with no position asked for is remembered, on the
  display it covers. It was never written, so each run opened from the configuration.
- A size or a position asked for just before a window leaves normal mode, or while it is minimized,
  is what it returns to on X11 and macOS; the snapshot named the one before it.
- A window on no display yet is not remembered. A Wayland window stored before the compositor showed
  it opened at half its size on a display of scale two.
- A Windows window that opens maximized says so before it is shown, instead of normal.
- `Platform::window_frame_inset` answers the frame of a window on Windows, where it answered none: a
  remembered window that fills the work area no longer reaches under the taskbar by its title bar.
