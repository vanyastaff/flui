### Fixed

- **`flui-material`**: an `AlertDialog`'s actions stand in a column where they are too wide for one
  row (a narrow window, long labels, a large text size), instead of leaving the dialog at its side.
- **`flui-material`**: a `Dialog` stands above the soft keyboard, and one opened by `show_dialog`
  keeps clear of the window's safe area.
