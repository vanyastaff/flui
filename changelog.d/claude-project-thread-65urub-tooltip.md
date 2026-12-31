### Added

- **`flui-widgets`**: `RawTooltip`, words that show beside a view while the pointer rests on it, the
  keyboard has the focus in it or a finger held it. The pointer may go over to the tip, a press or
  Escape sends it away, and Escape then closes nothing else. Assistive technology reads the words
  with the view, and as the name of an icon that has none. `Semantics::tooltip` says them alone.
- **`flui-material`**: `Tooltip`, the plain tooltip of Material 3, and `IconButton::tooltip`. The
  back button and the delete button of a chip show theirs.
