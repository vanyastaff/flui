### Fixed

- **`flui-objects`**: a text field scrolled a whole number of lines past its caret stays there when it is laid out again; rounding counted the caret's line as still in view, and the field jumped back to it.
