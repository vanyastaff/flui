### Added

- **`flui-interaction`**: `FocusCause::Press`, for a control that takes the focus by a press on it: what
  the pointer is on is not moved to be shown. The text fields ask for the focus with it.

### Fixed

- **`flui-widgets`**: a text field scrolls the page around it so that its caret is in view, 20 px clear
  of the edge: as it takes the focus, but for a press on it, as its caret or text changes, and as the
  page loses room to the on-screen keyboard. It scrolled its own text alone before, so Tab, typing and
  the keyboard could leave the caret off the screen.
