### Added

- **`flui-widgets`**: a menu on a popup of its window closes when the user presses in another window of the
  application (ADR-0536).
- **`flui-view`**: what opened a popup with `WindowHandle::open_popup` hears
  `Dismissed(PopupDismissal::PressOutside)` at such a press too.
