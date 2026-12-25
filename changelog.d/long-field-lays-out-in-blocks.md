### Added

- `flui_painting::LongTextPainter` lays out and paints a long text of one style in blocks of paragraphs: an edit lays out the blocks it touches, a viewport paints the blocks it shows, and every caret, line and selection query is exact over the whole text. `LineLayouts` are its lines by run and character, a block at a time ([ADR-0492](/docs/adr/ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)).
- `flui_foundation::TextEdit::between` finds the one stretch in which two texts differ, and `TextChange::between` in `flui_platform::text::store` gives it in UTF-16 units.

### Changed

- A key pressed in a text field of many lines costs what the screen shows and not what the text holds: in 10 000 lines it took 58 ms and takes 0.36 ms, and a caret move took 1.9 ms and takes 0.08 ms (headless, release, a 2.3 GHz Xeon, no assistive technology attached). On Android and the Web the host still reads the whole text for each.
- `RenderEditable::new` and `set_text` take the text and its style in place of an `InlineSpan`, and `boxes_for_range`, `has_layout` and `text_direction` replace `painter`. `set_text_sizing(Some(TextSizing::linear(factor)?))` replaces `set_text_scale_factor`, and `with_text_sizing` replaces `with_text_scale_factor`.
- `flui_platform::text::store::utf16` counts UTF-16 offsets a stride of bytes at a time.
