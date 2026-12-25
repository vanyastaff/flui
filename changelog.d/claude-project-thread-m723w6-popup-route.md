### Added

- `WindowHandle::open_popup` opens a popup on a surface of its own past the window's edge, where the
  window shows them (`WindowCapabilities::popups`): the `WindowPopup` it returns asks the window to
  show and move it, hears where it was placed or that it was dismissed, and closes it on drop. The
  headless host is the only one that shows such popups so far, and menus still open inside their
  window (ADR-0536).
- **`flui-testing`**: `HeadlessWindow::with_popups` gives a test's window an area for popups past its
  edge, `HeadlessWindow::popups` lists those it shows, and `HeadlessHost::report_popup` reports what
  became of one.

### Changed

- `PopupShow` holds the size, the corner, the anchor, the placement and the direction as its
  `page: PopupPage`, beside the id and the generation.
