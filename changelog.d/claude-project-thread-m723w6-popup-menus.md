### Added

- **`flui-widgets`**: `PopupRoute::anchored` hangs a route's page from a rectangle by a `PopupPlacement`. Where
  the window reports the screen around it, the page is on a popup of the window, past its edge, and the
  route goes with the popup when the window moves, is resized or hidden, or the system takes the popup
  away; elsewhere the page is placed in the overlay. `PopupRoute::inside_window` keeps it there. The headless
  window alone shows popups yet (ADR-0536).
- **`flui-view`**: `WindowPopup::follow_layout` records where a layout placed a popup's page; the window is asked to
  show it once the frame is laid out, and again only as it changes.
- **`flui-platform`**: `PopupDismissal::WindowChanged`, a popup taken away because its window moved, was resized
  or left the screen, or the monitor under it is gone.

### Changed

- **`flui-widgets`**: `MenuAnchor` and `ContextMenuArea` open their menu past the window's edge where the window
  shows popups.
