### Added

- **`flui-rendering`**: `PipelineOwner::hit_test_with_popups` hit-tests what is shown at a point of
  the window, the pages of its popups over it included, `shows_popup_at` says whether one is there and
  `surface_corner` where the surface that shows a node is in the window (ADR-0536 §6).
- **`flui-interaction`**: `HitTestProbe::shows_popup_at` and `HitTestHandle::shows_popup_at` say
  whether a popup of the window is at a point, where a drag has not left its window.

### Fixed

- **`flui-widgets`**: a `Draggable` on a menu that goes past its window's edge drops on the target of
  that menu under the pointer. It looked for one in the window, at the menu's own coordinates, before.
