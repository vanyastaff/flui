### Fixed

- **`flui-interaction`**: a word being composed is kept, and `on_changed` hears it, where application
  code ends the composition and closes the window from inside one call of the input method.
