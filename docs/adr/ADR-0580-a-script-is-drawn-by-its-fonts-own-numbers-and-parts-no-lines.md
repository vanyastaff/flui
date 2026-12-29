# ADR-0580: A superscript is drawn by its font's own numbers, and it parts no lines

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0310](ADR-0310-a-text-decoration-is-drawn-where-its-font-puts-it.md) (where an
  underline lies), [ADR-0533](ADR-0533-a-text-on-one-line-is-kept-as-its-glyphs-until-a-narrower-box-asks-of-it.md)
  (a text on one line kept as its glyphs),
  [ADR-0562](ADR-0562-a-recording-of-a-long-text-holds-the-lines-in-a-window-around-the-target.md)
  (a long text drawn over a window)
- **Revised:** 2026-12-29: the face asked for a script is the one of the weight and the slant of its phrase.
- **Sources:** read 2026-12-29: `flutter/flutter@3.50.1` (`dart:ui`'s `text.dart`, `text_style.dart`);
  `androidx/androidx@a011884c` (`BaselineShift.kt`); `chromium/chromium@0d74d3e9` (`inline_box_state.cc`);
  `mozilla-firefox/firefox@4f8f3070` (`gfxFont.cpp`, `nsFont.h`); the OpenType `OS/2` table; parley 0.14.0

## Context and problem statement

x², H₂O and the mark of a footnote had no style in FLUI. An application could set the phrase in a smaller
font, which left it on the baseline, or put a widget into the text, which breaks no line, is no text to
select or copy and has to be placed by hand. How does a style say that a phrase stands off the baseline,
how large is it drawn, and what becomes of its line?

## Decision drivers

- A footnote mark leaves the lines of its paragraph as far apart as they were.
- A script looks as its font's designer meant it, with no numbers from the application.
- The phrase stays text: selected, copied, broken across lines and cut by an ellipsis with the rest.
- A text without a script pays nothing, in memory or in time.

## Considered options

1. A shift alone, the size left to the author
2. The glyphs a font draws for scripts (`sups` and `subs`)
3. CSS's alignment of an inline box, `vertical-align` with a font size
4. Named scripts by the numbers of the font, and a shift by hand

## Decision

Chosen option: 4.

### §1. A style says where a phrase stands

```rust
// flui_painting::typography
#[non_exhaustive]
pub enum BaselineShift {
    Superscript,
    Subscript,
    /// In shares of the font size, up where positive.
    Em(f64),
}

impl TextStyle {
    pub fn with_baseline_shift(self, shift: impl Into<Option<BaselineShift>>) -> Self;
    pub fn baseline_shift(&self) -> Option<BaselineShift>;
}
```

It is inherited and merged as the other fields of a style are, and `Em(0.0)` puts a phrase back on the
baseline. A script inside a script is one script: the shift is told from the baseline of the line, not from
that of the enclosing phrase. A shift that is not finite in Parley's `f32` is
`TextLayoutError::InvalidBaselineShift`.

### §2. A script takes its size and its height from the font

The `OS/2` table states the size and the offset of a font's superscripts and subscripts. They are read of
the first family of the phrase's style, of its face nearest to the weight, as a reader's setting moves it, and
the slant. Many fonts leave them at zero or carry another font's, so they are taken only for a script of 0.4
to 0.9 of the font size that stands 0.05 to 0.6 of it off the baseline, a superscript above and a subscript
below (the table writes both offsets as positive), and a subscript no more than 0.4, below which its line
would grow. Where they are not taken, a script is two thirds as large, and a superscript is raised by a
third, a subscript lowered by a fifth.

A phrase shifted by hand keeps its size.

### §3. A shifted phrase is a box of no height

Its line height is zero, so the box of a script is a point inside the box its line has without it, for lines
as high as their font asks. The line is as high, and its baseline is where it was, whether the text around
the script is before it, after it or on another line. A paragraph of nothing but a script is as high as one
of plain text.

A line set lower than about seven tenths of its font size grows for a superscript. A shift by hand grows
its line once it lifts the phrase out of it. A script alone on its line, larger than the first text of the
paragraph, has a line of that first text's height. A widget inside a shifted phrase
stands on the shifted baseline and asks for its own height.

### §4. Its decoration stays with the line

An underline, an overline and a line through keep the height they have under the plain text beside the
phrase, so that a link with a footnote mark is underlined by one straight line. The underline leaves a
subscript that reaches into it free, as it leaves every letter (ADR-0552). The background of a phrase covers
its line's height, as every background does.

### Consequences

- Good, because one word in a style draws a script as its designer meant it, and no paragraph moves.
- Good, because a text without a shift asks for nothing more: the field is one of a style's rare ones, held
  on the heap by a style that sets one.
- Good, because a long text with scripts in it is still drawn over its window (ADR-0562): the search for
  the first run shown allows for a rise within a line.
- Bad, because the strokes of a script drawn smaller are thinner than those of the text beside it. A font
  with drawn scripts has better ones, which an application asks for by the feature `sups` or `subs`, and
  then without a shift.
- Bad, because a line through the text passes under a superscript and misses it.
- Bad, because a script with a colour of its own has a line of its own under it, as thick and as low as the
  smaller script's font says.
- Bad, because a screen reader is told the characters and not that they are raised: x² is read as "x2".

### Confirmation

- `a_script_stands_where_its_font_says`, `a_font_that_says_no_script_is_not_asked`,
  `a_script_asks_the_font_it_is_drawn_in`, `a_script_asks_the_face_of_its_weight`,
  `a_paragraph_shifts_what_no_span_does` and
  `a_shift_that_is_no_number_is_refused` (`crates/flui-painting/tests/baseline_shift.rs`) hold §1 and §2.
- `a_script_does_not_move_the_lines` and `a_cut_line_is_as_high_as_the_whole` (there) hold §3, for wrapped
  lines, lines an ellipsis cuts, a widget beside a script and lines of an explicit height.
- `an_underline_runs_straight_under_a_script` (`crates/flui-painting/tests/text_decorations.rs`) and
  `an_underline_leaves_the_ink_that_crosses_it_free` (`tests/skip_ink.rs`) hold §4.
- `a_shifted_text_inks_within_its_measured_box` (`src/parley_text/shape/tests.rs`) holds what is repainted.
- `runs_are_searched_only_where_their_baselines_fall` (`src/parley_text/shape/display.rs`) holds the window.
- `size_of::<TextStyle>() <= 80` holds the cost of a style without one.

## Pros and cons of the options

### 1. A shift alone, the size left to the author

Compose has this: `BaselineShift.Superscript` raises by half and changes no size.

- Good, because it is one number.
- Bad, because every script needs a font size beside it, which the author guesses, and which does not
  follow the font.

### 2. The glyphs a font draws for scripts

Flutter has `FontFeature.superscripts()` and `FontFeature.subscripts()` and no shift in its `TextStyle`.

- Good, because they are drawn, not scaled.
- Bad, because few fonts have them, and those often for digits alone: a phrase would be half raised, and
  nothing says so.

### 3. CSS's alignment of an inline box

HTML's `<sup>` is `vertical-align: super` in a smaller font. Chromium raises it by a third of the parent's
size and lowers `sub` by a fifth.

- Good, because authors of web pages know it.
- Bad, because the raised box makes its line higher, so the lines of a paragraph with a footnote part. It is
  the known defect of the form, and every site corrects it by hand with `line-height: 0`.

### 4. Named scripts by the numbers of the font, and a shift by hand

- Good, because the font is asked, and a paragraph keeps its lines.
- Neutral, because a font whose numbers are wrong within the bounds of §2 is believed.
- Bad, because the face asked is the style's first: a script in a fallback face is as large as the first
  face says.
