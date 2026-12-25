### Added

- **`flui-objects`**: `RenderPopup` holds the page of a popup in its window's tree and records it for
  the popup's own surface: no ancestor clips, fades or moves it there, the window's hit test and
  input regions leave it out, and a screen reader finds it whole past the window's edge. An ancestor
  that paints none of its children shows no page. The engine
  draws no popup's surface yet, and menus still open inside their window (ADR-0536).
- **`flui-rendering`**: `Boundary::Popup`, `RenderObject::is_popup_boundary` and
  `PaintContext::with_popup`, for a render object that shows its subtree on a popup's surface.
- **`flui-layer`**: `Layer::Popup` and `PopupLayer`, the subtree a popup's surface shows.
