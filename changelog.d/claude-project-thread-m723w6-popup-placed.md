### Added

- **`flui-widgets`**: where the window system places popups itself, a menu goes on a popup too: the page
  waits for its place, is held to the room it is given where that is less than it asked for, and asks again
  as its content changes
  (ADR-0536). No native host reports such popups yet.
- **`flui-view`**: `WindowPopup::placed` and `PopupPlace`.
- **`flui-objects`**: `RenderPopup::shown`.
- **`flui-platform`**: `PopupPlacement::starting_on`.
