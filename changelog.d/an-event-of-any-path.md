### Fixed

- **`flui --json`**: an event that names a file or a directory whose name is not Unicode is written, with
  `U+FFFD` in place of what is not text; the command panicked or left the event out
  ([#4484](https://github.com/vanyastaff/flui/issues/4484)).
