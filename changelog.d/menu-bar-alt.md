### Added

- **`flui-widgets`**: Alt works a `MenuBar`. Tapped on Windows it goes into the strip and out of it,
  and with a letter it opens the title that begins with it everywhere but on Apple's systems, on a
  layout without Latin letters by the key's place.
- **`flui-widgets`**: a menu closes, and a `MenuBar` gives the focus back, as the user goes to
  another window.
- **`flui-interaction`**: `FocusManager::is_tap` tells the release of a key pressed for its own sake
  from one held for a chord, a pointer press or a wheel.
- **`flui-widgets`**: a `Shortcuts` chord with Alt on a layout without Latin letters is matched by
  the key's place, as one with Control is.
- **`flui-native`**: on Windows a key-down with Alt says a letter outside ASCII of the layout ("ф", "ü"), and not
  the Latin one of its virtual key.
- **`flui-testing`**: the state of a `HeadlessHost` window says whether the user works in it, as
  `set_window_focused` and `focus_window` report it; before, it always said that they do.
