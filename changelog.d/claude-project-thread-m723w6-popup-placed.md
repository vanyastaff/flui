### Added

- **`flui-widgets`**: where the window system places popups itself, a menu goes on a popup too: the page
  waits for its place, fills the rectangle it is given and asks again as its content changes (ADR-0536).
  No native host reports such popups yet.
- **`flui-rendering`**: `BoxLayoutContext::child_dry_layout`, the size a box child would take, asked from
  its parent's layout; `SingleChildLayoutDelegate::fixed_child_size` and `child_would_take`, for a child
  whose size something outside the layout chose.
- **`flui-objects`**: `RenderPopup::shown`.
- **`flui-platform`**: `PopupPlacement::starting_on`.
