### Fixed

- **`flui-widgets`**: a `\r\n` an input method writes over a line break of the field is one break. The field of many
  lines took it as two where the text after it was unchanged.
- **`flui-widgets`**: an input method that deletes the selected text and leaves the caret before it no longer panics
  the field (`byte range starts at 4 but ends at 1`). The deletion is one step of the undo history.
