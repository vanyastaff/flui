# ADR-0574: A text names its language, and the language picks its glyph forms and its Han faces

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-29: §4 points to ADR-0590, which tells a screen reader the language.
- **Related:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §7 (the fallback order, whose Han list this makes one per language),
  [ADR-0271](ADR-0271-the-host-feed-asks-the-platform-which-faces-fall-back.md) §4 (the host's
  answer, still for the host's first locale)
- **Sources:** `flutter/flutter@3.50.1`; Chromium `third_party/blink/renderer/platform/text/layout_locale.cc`
  on main, read 2026-12-29; parley and fontique 0.14.0, parley_engine 0.14.0, harfrust 0.16.2

## Context and problem statement

Some characters are drawn differently in different languages: one Han code point has Japanese, Korean,
Simplified and Traditional forms, Serbian and Russian share Cyrillic letters whose italics differ, and
Romanian puts a comma where Turkish puts a cedilla. A font holds such forms under its `locl` feature,
which a shaper applies only when it is told the language. FLUI told it none, so no text had them. The Han
fallback list was picked once for the process by the host's locale: an application showing Japanese on a
German or a Chinese system drew it in Simplified Chinese forms, whatever `WidgetsApp::locale` said.

Which value carries the language, where does it come from when nobody writes it, and what does it pick?

## Decision drivers

- An application whose locale is set gets the right forms with no line written.
- A phrase in another language can say so, in the middle of a paragraph.
- A text that names no language draws as it does today.
- A page holds one paragraph for every text: neither its memory nor its frame grows for this.
- A malformed tag is an error where it is written, not a silent default at layout.

## Considered options

1. A tag as a string in the style, parsed at every shaping
2. The language in the ambient `DefaultTextStyle`
3. A parsed language in the style, and a default for the paragraph read from the ambient locale
4. One language for a UI runtime, handed to its text context
5. As 3, with an inherited scope of the language alone

## Decision

Chosen option: 3.

### §1. The language is a parsed value

```rust
// flui_painting::typography
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextLanguage { /* language, script and region in 6 bytes */ }

impl FromStr for TextLanguage { type Err = InvalidTextLanguage; }

impl TextStyle {
    pub fn with_language(self, language: impl Into<Option<TextLanguage>>) -> Self;
    pub fn language(&self) -> Option<TextLanguage>;
}
```

It keeps the language, the script and the region of a BCP 47 tag. Variants and extensions are checked and
dropped, because Parley's `Language` holds none: a font's forms for a variant (`-fonipa`, `-polyton`) are
out of reach. `Display`, `Debug` and serde give the tag.

The parser checks the shape of a tag and not the registry: `jp` and `en-UK` pass and pick nothing. It
refuses an empty subtag (`ja-`), an extended language (`zh-yue`, whose own tag is `yue`), a private-use tag
and a word.

It is not `flui_platform::Locale` (ADR-0173), which keeps the whole tag on the heap for the choice of
resources, and on which `flui-painting` does not depend. `Localizations` turns one into the other.

A style's language is inherited, merged and compared as its other fields are. It shapes the text, so a
change of it lays the text out again.

### §2. A paragraph has a language its styles override

`ParagraphSpec`, `TextPainter`, `LongTextPainter`, `RenderParagraph` and `RenderEditable` take a
`language: Option<TextLanguage>` beside the direction. It holds where no style names one. A style's wins
over it at any distance, that of a `DefaultTextStyle` above the nearest `Localizations` included, so a
language belongs in the style of a phrase and not in that of a page.

`Text`, `RichText` and `EditableText` give it the locale of the nearest `Localizations`. The locale is
parsed once, where `Localizations` builds, and is published by the `Directionality` it already puts under
itself, which only `Localizations` can give a language. A text then reads its direction and its language
of one ancestor. Under a `Directionality` an application writes, or with a direction of its own, the
language is one dependency more.

`CustomPaint` gives it to its painters. `RenderCustomPaint` holds it as a `PainterLanguage`, and
`CustomPaintContext::text` lends the text context with it, as the `default_language` of the
`TextMeasurement`: it holds for a `TextPainter` that is set none. A change of it paints again a box one of
whose painters has asked for the text context, whatever `should_repaint` answers, and marks nothing
elsewhere. A painter whose `writes_text` answers `false` is given none, is refused the text context, and
leaves its box without the dependency. A text a painter laid out outside its paint and keeps is as it was
laid out: its author names the language.

The two are fields of that dependency (`FieldMask`): what reads the direction alone is not rebuilt when
the language changes.

A locale that is no `TextLanguage` gives none.

### §3. The language picks the Han faces, and one that names none leaves the host's

The collection holds, beside each script's default list, one Han list for each of Japanese, Korean, Hong
Kong, Taiwan and Simplified Chinese. The list of the host's own language is the default one. Each other
starts with the platform table's faces for its language, then the faces the host itself draws kana with
(Japanese) or hangul (Korean), which hold that language's Han characters too, then the default list.

- `Han::named(tag)` says which of the five a tag names. A Chinese tag's script goes before its region,
  and Cantonese is Hong Kong's unless its script or its region says otherwise. Chinese in another script
  (`zh-Latn`) names none.
- `zh` says neither Simplified nor Traditional, and `zh-Hant` not whose. On a host whose own Han is Hong
  Kong's or Taiwan's each takes that one. On any other `zh` is Simplified and `zh-Hant` is Taiwan's.
- A tag that names one is handed to Parley under that list's key: `ja`, `ko`, `zh-HK`, `zh-MO`, `zh-TW`,
  or `zh-SG` for Simplified Chinese. fontique takes `zh` and `zh-CN` for the default key, which is the
  host's list, and reads `zh-Hans-HK` as Hong Kong's. `zh-SG` is the one Simplified key with a list of its
  own, and a shaper reads the same OpenType language from it.
- Any other tag goes as it is. It asks no Han list, so `en` on a Japanese system keeps the Japanese faces.

fontique tells more languages apart than those: Persian, Urdu, Marathi, Yiddish and others have a key of
their own in their script, and a key nobody wrote answers with none of the script's faces. So every such
key is written, with the script's own list.

### §4. A screen reader is told by another record

The language of a text reaches the semantics tree by
[ADR-0590](ADR-0590-a-reader-speaks-words-in-their-language-and-a-label-has-it-only-where-all-its-words-do.md):
`Localizations` states its locale for all beneath it, and a text only a language that differs.

### Consequences

- Good, because an application in a language other than the system's draws Han text in its own forms, and
  `locl` works in every script.
- Good, because the ambient language costs a text no allocation, and 6 bytes of its paragraph. A style
  that names one keeps it with its other rare fields, on the heap.
- Bad, because a change of the application's locale lays out every text, those included whose glyphs stay.
- Bad, because the host is asked for its faces in its own locale only. Chinese on a phone in another
  language takes the host's list, and a Japanese line there can mix two faces where the first lacks a
  character. A pan-CJK face draws the right forms by `locl` all the same.
- Bad, because a `CustomPaint` depends on the language unless each of its painters answers that it writes
  no text (`CustomPainter::writes_text`), as every painter of the kits does: whether another writes is
  known once it has painted.
- Bad, because the list goes by the character's script: Bopomofo, and punctuation after a Latin word, keep
  the host's faces ([gaps](../gaps.md#locale-edge-layout-direction-per-app-language-system-fonts-and-fallback)).
- Neutral, because lines break where they did: Parley reads the language only under looser rules than the
  ones FLUI asks for.

### Confirmation

- `a_language_picks_its_glyph_forms` and `a_painter_is_set_a_language`
  (`crates/flui-painting/tests/text_language.rs`) draw one letter in two languages of a font with `locl`,
  by the span, the root style, the paragraph and both painters.
- `a_language_is_part_of_what_a_text_is_found_by` holds the shape cache's key, and
  `a_language_moves_no_line_end` the line breaks (both there).
- `han_of_a_language_starts_with_its_faces`, `a_language_is_shaped_under_the_tag_of_its_faces`,
  `every_language_fontique_tells_apart_is_written` and
  `a_language_with_no_faces_of_its_own_keeps_its_scripts` (`src/text_layout/fallback_chain.rs`) hold the
  lists of §3, and `a_han_character_is_drawn_in_a_face_of_its_language`
  (`src/text_layout/collection/tests.rs`) the face a character is drawn in, on hosts of four languages.
- `texts_are_drawn_in_the_language_of_the_locale` (`crates/flui-widgets/tests/localizations.rs`) holds §2:
  a text and a field, a `Directionality` between, a direction of their own, a changed locale, and a reader
  of the direction that is not rebuilt.
- `a_custom_painter_writes_in_the_language_of_the_locale` (there too) holds it for a painter,
  `another_language_repaints_only_the_painter_that_wrote`
  (`crates/flui-rendering/tests/custom_paint_text.rs`) what a change paints again, and
  `a_measurement_gives_a_text_its_language` (`crates/flui-painting/tests/text_language.rs`) that no kept
  layout answers in another language.
- `size_of::<Option<TextLanguage>>() == 6`, `size_of::<TextStyle>() <= 80` and
  `size_of::<RenderParagraph>() <= 400`, with the perf baselines of the text scenarios, hold the cost.

## Pros and cons of the options

### 1. A tag as a string in the style, parsed at every shaping

- Good, because it adds no type.
- Bad, because a malformed tag is found at layout, where nobody can answer it, and each one is on the heap.

### 2. The language in the ambient `DefaultTextStyle`

- Good, because nothing new crosses from the widgets to the paragraph.
- Bad, because a button, a menu or an application sets that style whole, and the language is lost there.

### 3. A parsed language in the style, and a default for the paragraph read from the ambient locale

- Good, because both the application and a phrase can say it, and the nearer one wins.
- Bad, because the default passes through every kind of painter.

### 4. One language for a UI runtime, handed to its text context

- Good, because no text holds anything.
- Bad, because a subtree under its own `Localizations` would be drawn in the application's language.

### 5. As 3, with an inherited scope of the language alone

- Good, because a `Directionality` knows nothing of languages.
- Bad, because every text of every page then holds one dependency more, which is what 3 asks only of the
  texts under an application's own `Directionality`.

## More information

- Flutter takes `RichText.locale`, then `Localizations.maybeLocaleOf`
  (`packages/flutter/lib/src/widgets/basic.dart:6674`), so §2 is what an author from there expects.
  `RichText` has no such parameter here: its root style says it.
- Blink's `LayoutLocale::LocaleForHan` takes the content's language where it names a Han script, else goes
  through all the languages the user prefers, then the system's. FLUI asks the first of them only.
- Looser line breaking, or asking the host for a second language's faces, would reopen §3.
