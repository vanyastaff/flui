### Added

- **`flui-platform`**: a window says where a popup of it may go past its edge
  (`WindowState::popup_area`: the monitors' work areas around it, the output its compositor places a
  popup on, or inside the window alone) and takes `WindowCommand::Popup` to show, move and close one
  on a surface of its own. `WindowCapabilities::popups` says whether it can; the headless host is the
  only one that does so far, and menus still open inside their window
  ([ADR-0536](/docs/adr/ADR-0536-a-popup-is-a-subtree-of-its-window-drawn-on-a-surface-past-its-edge.md)).
- **`flui-foundation`**: `PopupId`, the identity of one popup.
