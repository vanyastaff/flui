### Added

- **`flui-native`**: a menu goes past the edge of its window on X11: a popup is an override-redirect
  window, with room for its shadow where a compositing manager runs. A menu a press opened holds the
  pointer and the keyboard, and a press outside the application, or on a title bar the application
  draws, closes it (ADR-0536).
