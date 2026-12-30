### Fixed

- **`flui-widgets`**: a selection replaced by a text that differs from it by one character, as "ab" by
  "a", is a step of its own in a text field's undo history. It joined the letters typed or deleted
  right after it, so one undo took back both.
