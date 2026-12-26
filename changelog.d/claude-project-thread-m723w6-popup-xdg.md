### Added

- **`flui-native`**: a menu goes past the edge of its window on Wayland: a popup is an `xdg_popup` of
  its window, which the compositor places and may move or take away (ADR-0536). It takes xdg-shell 3;
  under an older one menus stay inside the window.
- **`flui-platform`**: `PopupPage::side_at` says which side of the anchor a compositor put a popup on.
