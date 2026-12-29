### Added

- **`flui-objects`**: `RenderOverPopups` shows its child where it stands and over the page of each
  popup of the window it crosses (ADR-0536).
- **`flui-rendering`**: `PaintContext::with_over_popups` and `FragmentScope::OverPopups`.
- **`flui-layer`**: `Layer::OverPopups`, `OverPopupsLayer`, `SceneVersion::over_popup` and
  `PopupView::page_to_surface`.

### Fixed

- **`flui-widgets`**: the feedback of a `Draggable` is seen over a menu that has a surface of its own,
  under which it went.
