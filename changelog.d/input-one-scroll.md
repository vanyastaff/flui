### Changed

- **`flui-platform`**: `PointerMove::try_coalesce_from` keeps the latest `COALESCED_HISTORY_LIMIT`
  readings itself.
- **`flui-protocol`** (0.54): a recorded scroll carries the place its event named
  (`native_recording::Scroll::position`).

### Removed

- **`flui-platform`**: `PointerMove::try_coalesce` and `PointerMove::retain_latest_coalesced`. Fold a
  move with `try_coalesce_from`.

### Fixed

- **`flui-native`**: a native recording made on macOS, iOS or the Web holds the scrolls of the mouse
  and the trackpad, so its replay scrolls too.
- **`flui-native`**: a scroll amount that is not finite does the same on every host: it moves nothing,
  and inside a trackpad gesture its phase still arrives. Android dropped the phase, and macOS and
  Wayland turned such a wheel notch into a scroll of zero.
