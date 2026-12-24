### Added

- The widget `KeepScreenOn` keeps the display lit while it is on a page the user sees: a video, a
  recipe, a route. `WindowHandle::keep_screen_on` is the same without a widget, for as long as the
  `ScreenHold` it returns lives. Holds add up, and a window lets the screen go on every platform
  while the system reports it hidden, minimized or covered. It works on Windows, macOS, iOS,
  Android, X11, Wayland and in browsers with a screen wake lock;
  `WindowCapabilities::keeps_screen_on` says where it can.

### Fixed

- A `Router` in a sliver that `SliverVisibility` or `SliverOffstage` hides takes no Back until it is
  shown again, as one under `Visibility` or `Offstage` already did not.
