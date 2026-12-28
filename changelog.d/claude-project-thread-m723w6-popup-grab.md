### Added

- **`flui-native`**: a menu opened by a press takes the pointer and the keyboard on Wayland
  (`xdg_popup.grab`), so a press in another application closes it (ADR-0536).
- **`flui-interaction`**: the details of a tap, a double tap and a long press name the press they were
  recognized from (`press`).
- **`flui-platform`**, **`flui-view`**: `PopupShow::opened_by` and `WindowPopup::opened_by` name the press
  that opened a popup, `WriterSource::write_for_press` runs a callback that answers a press, and
  `WriterSource::answered_press` says which.
