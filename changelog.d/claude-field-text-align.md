### Added

- `EditableText::text_align` in `flui-widgets` aligns each line of a field
  within its width, as Flutter's `textAlign` does, and a rebuild with another
  alignment moves the text and the caret. The default, `TextAlign::Start`, is
  what fields did before. `RenderEditable` in `flui-objects` gains
  `set_text_align` and `text_align` for it.
