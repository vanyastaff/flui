### Added

- `EditableText::read_only` in `flui-widgets` makes a field that can be
  focused, selected and copied from but not edited, as Flutter's `readOnly`
  does. Typing, deleting, cutting, pasting, undo and a line break do nothing,
  no caret shows, no input method is asked for, and assistive technology is
  told the field is read-only and offered no way to set its value. Unlike
  `enabled(false)`, the field stays focusable. The default, `false`, is what
  fields did before.
