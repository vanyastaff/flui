### Added

- **`AppBar` and `CupertinoNavigationBar`** name the icons of the status bar by their own background, so the
  clock is seen on a deep bar of a light application, as in Flutter. Through a translucent bar the page's
  colour counts.

### Changed

- **`PlatformSystemChrome::set_overlay_style`** takes an `Option`. A page that names no
  `SystemUiOverlayStyle` gives the bar back to its host, which draws the icons seen on the window's colour. It
  kept those of the page before it.
