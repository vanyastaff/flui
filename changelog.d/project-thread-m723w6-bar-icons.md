### Added

- **`AppBar`, `SliverAppBar` and `CupertinoNavigationBar`** name the icons of the status bar by their own
  background, so the clock is seen on a deep bar of a light application, as in Flutter. The bar's word goes
  before that of an `AnnotatedRegion<SystemUiOverlayStyle>` around it; `system_overlay_style` names others,
  for a bar over a picture or over a page of another colour than the theme's.

### Changed

- **`PlatformSystemChrome::set_overlay_style`** takes an `Option`. A page that names no
  `SystemUiOverlayStyle` gives the bar back to its host, which draws the icons seen on the window's colour. It
  kept those of the page before it.
