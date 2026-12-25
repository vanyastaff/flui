### Changed

- A turn of a desktop event loop asks its windows what they need without copying the list of them:
  X11, Wayland, Windows and macOS hold their windows in one structure a loop walks while a window's
  handler opens or closes others. An X11 turn also reads its events into a buffer it keeps.

### Fixed

- On macOS, a window that closed while something still held it can no longer be found as the owner
  of a new window.
