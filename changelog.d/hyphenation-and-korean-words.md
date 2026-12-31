### Added

- **`flui-painting`**, **`flui-widgets`**, **`flui`**: `Hyphens::Auto` parts a word at the end of a line by the
  patterns of its language and shows a hyphen there. The patterns are compiled in by the feature
  `english-hyphenation` (English) or `hyphenation` (48 languages); both are off by default
  ([ADR-0631](/docs/adr/ADR-0631-a-word-is-parted-by-the-patterns-of-its-language-and-korean-breaks-between-words-where-a-text-asks.md)).
- **`flui-painting`**, **`flui-widgets`**: `WordBreak::KeepHangul` ends a line of Korean between words and leaves
  Chinese and Japanese as they were, and `WordBreak::KeepAll` is `word-break: keep-all` of CSS
  (`Text::word_break`, `RichText::word_break`, `TextPainter::set_word_break`, `RenderParagraph::set_word_break`).
- **`flui-widgets`**: `DefaultTextBreaks` gives the hyphens and the word break to every text below it.
