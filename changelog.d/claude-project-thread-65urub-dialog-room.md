### Changed

- **`flui-material`**: `AlertDialog::actions` takes no flex children: a `Spacer` or an `Expanded`
  among them is refused when the dialog is mounted.

### Fixed

- **`flui-material`**: an `AlertDialog`'s actions stand in a column where they are too wide for one
  row (a narrow window, long labels, a large text size), instead of leaving the dialog at its side.
- **`flui-material`**: a `Dialog` stands above the soft keyboard, and one opened by `show_dialog`
  keeps clear of the window's safe area, which its builder reads as already kept clear.
