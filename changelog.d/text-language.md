### Added

- `TextLanguage` and `InvalidTextLanguage` in `flui-painting`, exported from `flui::painting` and `flui-sdk` too, `TextStyle::with_language` and `TextStyle::language`: the language of a phrase, parsed from a BCP 47 tag, picks the glyph forms of its font (`locl`) and the faces of its Han characters (ADR-0574). `TextPainter`, `LongTextPainter`, `ParagraphSpec`, `RenderParagraph` and `RenderEditable` take one for the text no style names one for.

### Changed

- `Text`, `RichText` and `EditableText` are drawn in the language of the nearest `Localizations`: an application in Japanese on a German system has Japanese forms of Han characters, where it had Simplified Chinese ones. A change of the locale lays them out again.
- A system in Cantonese (`yue`) starts its Han characters with Hong Kong's faces, not the Simplified Chinese ones.
