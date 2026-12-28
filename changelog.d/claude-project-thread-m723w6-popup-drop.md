### Added

- **`flui-rendering`**: `PipelineOwner::hit_test_with_popups` hit-tests what a point of the window's
  content shows, the pages of its popups over the window included (ADR-0536 §6).

### Fixed

- **`flui-widgets`**: a `Draggable` on a menu that goes past its window's edge drops on the target
  under the pointer, on that menu and in the window. It looked for targets at the menu's own
  coordinates in the window before.
