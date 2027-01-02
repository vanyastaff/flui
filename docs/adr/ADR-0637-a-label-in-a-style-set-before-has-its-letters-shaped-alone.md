# ADR-0637: A label in a style set before has its letters shaped alone

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Supersedes:** [ADR-0533](ADR-0533-a-text-on-one-line-is-kept-as-its-glyphs-until-a-narrower-box-asks-of-it.md)
  §1 only (that a `Label` is always copied from a layout Parley has built)
- **Superseded-by:** [ADR-0638](ADR-0638-a-paragraph-in-a-style-set-before-ends-its-own-lines.md) for §3 only (that a text
  whose line leaves its box, one with a ligature and one over 256 bytes are Parley's)
- **Related:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (Parley shapes), [ADR-0505](ADR-0505-a-glyph-is-looked-for-in-every-family-its-style-lists.md)
  (each character is looked for in every family listed)
- **Sources:** `parley` and `fontique` 0.14.0, `parley_engine` 0.14.0 (`src/shape/shaper.rs`,
  `shape_item`), `harfrust` 0.16.2; `chromium/chromium@04aee1d1`
  `third_party/blink/renderer/platform/fonts/shaping/ng_shape_cache.h`, `plain_text_node.cc:369`,
  `font_fallback_list.cc:300`; `google/skia@402696f5` `modules/skparagraph/src/ParagraphCache.cpp:44`;
  `zed-industries/gpui@17109f07` `crates/gpui/src/text_system/line_layout.rs`;
  `pop-os/cosmic-text@f9a7e68` `src/shape.rs:430`; Android `BoringLayout.java` (`isBoring`)

## Context and problem statement

A page of 1000 orders opens with some 3000 short texts the shape cache has not met. Laying one out takes
70 000 instructions, of which the shaper, `harfrust`, takes 6 800. The rest finds out again what the last
text in that style found out: which families a style names, which face draws a character, the metrics of
the face, the line's box, what script the text is of, where a line of two words may break. Text is 43 % of
the page's start.

A page has hundreds of texts in each of some ten styles. What of a label can be taken from an earlier one
in its style, with no answer changed?

## Decision drivers

- No visible difference: kerning, ligatures and features stand as Parley has them, bit for bit.
- Parley stays the one that reads the fonts, orders the text and breaks lines (ADR-0416).
- The text a page shows first is text no cache has, so a cache of results does not help it.
- A wrong guess at a text is worse than a slow one: what is not certain goes the long way.

## Considered options

1. Keep what Parley said of a style, and shape the letters of its next labels with the same shaper.
2. Keep the glyphs of each word in a style, and put texts together of words.
3. An engine of our own beside Parley for text in Latin letters.
4. Make each step of Parley's cheaper, upstream.

## Decision

Chosen option: 1, because it takes three quarters of a label's cost and shapes every text whole.

§1. **The first two labels of a style are Parley's.** `PreparedStyles` (`parley_text/shape/prepared.rs`), one in
each `TextContext`, keeps of the second what the style alone decides: the face with its variation, size and
metrics, the line's box, the features, the language, the spacing with what synthetic bold adds to it, and
`harfrust`'s plan. A style is known by all a paragraph is shaped from beside its text, and by the script.

§2. **The next one is its letters.** They go to `harfrust` whole, with the settings Parley gives it, and
become a `Label`. The least width of the text, which needs the places a line may end at, is found when
something asks.

§3. **What is not certain is Parley's.** A text is set so only where all of these hold:

- one span, left to right, no ellipsis, indent, justification, automatic hyphens or tailored breaks, no
  white space at its end, at most 256 bytes: what a `Label` may be (ADR-0533 §1);
- its characters are of a list (`script_of`) of those that Parley shapes as one run, each a cluster of its
  own: the letters of one script among Latin, Cyrillic and Greek, figures and common punctuation;
- the face has each of them, and the shaper gives one glyph a character, at its pen;
- its line fits the box, where the text wraps.

A style is kept with settings only where its face is the very first one Parley asks for a character, and
covers no part of Unicode alone: otherwise another character may be of another face. Words set apart and
text off its baseline are Parley's.

§4. **A style proves itself.** The text it is learnt from is shaped once more with the settings taken, and
where a letter, an advance or the width differs by a bit, every text of the style is Parley's. That is a net
under the tests below and no proof: a setting that this one text does not show passes it.

§5. **It lives as long as the fonts do.** A context keeps the 32 styles asked for lately, and of a style met
once its name alone: a text whose size moves has another style in each frame. A new generation of
the font collection, or a `reclaim`, lets go of all of them.

### Consequences

- Good, because a label takes 17 000 instructions in place of 70 000, and the start of the 1000-order
  page a third less.
- Good, because a text measured against a fast answer and a slow one gives the same: nothing of the
  layout depends on which it had.
- Bad, because the settings Parley gives its shaper are written here a second time. A Parley upgrade that
  changes them is found by the tests below, which an upgrade runs, and by §4 where the text shows it.
- Bad, because a page with more than 32 styles in turn has each label looked for among them and laid out by
  Parley as before.
- Bad, because `harfrust` is a dependency of `flui-painting` of its own, whose version follows Parley's.
- Neutral, because text that wraps, and text in Arabic, Indic or East Asian scripts, costs what it did.

### Confirmation

- `a_label_in_a_known_style_answers_as_parleys_does`: texts in three scripts, each in ten styles, against
  Parley's layout of the same: every answer ADR-0533 compares, bit for bit.
- `every_character_taken_for_plain_is_plain_to_parley`: each character of `script_of`, alone, twice, and
  between letters and figures.
- `what_a_style_does_not_tell_is_parleys`: a text for each rule of §3, which Parley sets.
- `some_styles_stay_parleys` for the styles §3 leaves out, and `letters_that_differ_from_a_labels_are_told_apart`
  for §4.
- `a_label_in_a_known_style_moves_to_other_boxes`: a narrower box breaks it, and a wide one has it whole.
- `the_letters_are_those_of_their_language`, `another_style_is_learnt_anew`: what a style is known by.
- `another_style_is_learnt_anew` and `the_styles_kept_are_those_asked_for_lately` for §5.
- `dashboard_startup_1000` and `dashboard_page_overview_1000` hold the instructions.

## Pros and cons of the options

### 1. What Parley said of a style, and the letters by the same shaper

- Good, because a kern across a space or a ligature stays: the shaper sees the whole text.
- Good, because it helps a text no one has shown before.
- Bad, because it depends on what Parley gives its shaper.

### 2. The glyphs of each word

- Good, because a word met again shapes nothing.
- Bad, because a font may kern or join across a space. Blink asks each font for that
  (`HasSpaceInLigaturesOrKerning`) before it parts a text, and where page text is laid out it no longer
  parts any: `NGShapeCache` keeps whole texts of at most 30 characters, and words are left to canvas text.
- Bad, because shaping is a tenth of a label's cost, so a word kept saves little of it.

### 3. An engine of our own

- Good, because every step is ours to cut.
- Bad, because the families, fallback and breaks would be decided in two places, and a page with both
  would show it.

### 4. Upstream

- Good, because every text gains.
- Bad, because Parley finds a style anew in each builder by design: sharing it between layouts is a new
  kind of object there. The wrapping paragraph still waits for it.

## More information

Whole lines are what Skia's paragraph keeps (128 of them), GPUI keeps for two frames, and egui for as long
as they are shown: caches of results, which FLUI has (`shape_cache`). Android's `BoringLayout` skips the
general layout for a text without breaks, tabs and right-to-left characters, and measures the font for
each. This is to be looked at again where Parley offers a resolved style that layouts share.
