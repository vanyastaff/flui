### Fixed

- On macOS a click with Control held is a secondary click, from the press to the release, so it opens
  the context menu as it does in the system's own applications. While the pointer is locked it stays
  the primary button's. A browser on macOS or an iPad, which reports it as a primary press, now does
  the same.
- On macOS the cursor a page chose is back once a menu closed over the window, the mouse returned to
  it or a native view under it went away: AppKit showed the arrow until the page asked for another.
