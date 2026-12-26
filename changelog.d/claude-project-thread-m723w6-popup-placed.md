### Added

- **`flui-widgets`**: where the window system places popups itself, a menu goes on a popup too: the page
  waits for its place, stays inside the rectangle it is given and asks again as its content changes
  (ADR-0536). No native host reports such popups yet.
- **`flui-view`**: `WindowPopup::asked_size`.
- **`flui-objects`**: `RenderPopup::shown`.
- **`flui-platform`**: `PopupPlacement::starting_on`.
