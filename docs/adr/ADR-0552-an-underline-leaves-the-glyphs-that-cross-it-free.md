# ADR-0552: An underline leaves the glyphs that cross it free, by their outlines and where the painter records it

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-28
- **Revised:** 2027-01-01: Confirmation names `crates/flui-painting/tests/skip_ink.rs` directly.
- **Supersedes:** [ADR-0310](ADR-0310-a-text-decoration-is-drawn-where-its-font-puts-it.md) §1 for the
  fields of `TextDecoration` only (it gains `skip_ink`) and §4 for the length of an underline and an
  overline only (each ran the whole of its stretch)
- **Related:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §4 (the kept lines and their
  glyphs), [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  (what a cut line shows), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §4 (a rectangle's edges on the grid)

## Context and problem statement

An underline ran through the tails of `g`, `p` and `y`. The two shapes merge at text sizes, and a word
of a link is harder to read than the same word plain. CSS asks for the line to be interrupted by
default (`text-decoration-skip-ink: auto`), and the browsers do so. Flutter 3.50.3 does not: its
`TextDecoration` (`engine/src/flutter/lib/ui/text.dart:1362`) has no such property. Where does the line
stop, who finds that out, and for which glyphs?

## Decision drivers

- The gap is where the ink is, for any face, size, slant and thickness, and not by a list of letters.
- One line for every reader: a span's underline, a composing one and one of a long text are the same.
- The recorded picture stays rectangles and paths (ADR-0066): no new op, no second text pass.
- Paid by decorated text alone, and not again when the same text is painted again.
- A decoration says something (a link, a misspelling), so it never vanishes.

## Considered options

1. The painter finds where outlines cross the line and records the line in runs.
2. The engine draws the line under a mask of the glyphs grown by a margin, or subtracts their distance
   field.
3. The painter clips the line by a rectangle for each glyph, as Chromium does.
4. A list of the letters with tails.

## Decision

Chosen option: 1, because the answer depends on the layout alone, so it is found once and every target
and zoom draws the same line, with the ops there are.

### §1 The value

`TextDecoration::skip_ink: TextDecorationSkipInk` has CSS's three values. `Auto`, the default, leaves
glyphs free but for those of clusters that start with a Han, kana, Bopomofo or Hangul character or the
punctuation set with them: their boxes reach down to the line one after the other, and CSS says not to
skip them. `All` leaves every glyph free and `None` runs on. It speaks of underlines and overlines; a
line-through crosses the glyphs by its purpose. Between two decorations that differ in it, it switches
at the midpoint, and their colour and thickness still blend.

### §2 Where the ink is

`ParagraphLayout::ink_within(bands, skips, found)` walks the glyphs of the kept lines where they are
shown, those of an ellipsis among them, and tells the left and right end of each inside a band of its
line. `OutlineSpans` (`crates/flui-painting/src/glyphs/outline_span.rs`) reads them from the face's
unhinted outline with the run's axes, slant and synthetic bold, once for each letter of the runs set
alike. A glyph gives one span: the bowl of a `g` is not underlined inside. A glyph without an outline
(a bitmap) gives none, and the line runs on behind it.

The band is what the line covers, less a quarter of its thickness at the top and at the bottom, so that
a round letter that dips to the line does not break it. For a wavy line it is the two thicknesses under
the line's top less that quarter: a crest rises over it, but is seldom where a letter stands, and a thick
wave would find every letter there. Every glyph of the line within four em of the stretch is looked at,
so a tail from the letter beside a link is left free too.

### §3 What is drawn

- Each span is left out with the line's thickness beside it, or the font's own where the line is
  thicker.
- A run too short to show its style is not drawn: one shorter than the line is thick, than three and a
  half thicknesses for dots and than four for dashes, which could fall between two of them.
- A stretch that would be left with nothing is drawn whole: a linked `g` is still seen to be a link. A
  word of tails in a longer stretch does lose its line.
- `Solid` and `Double` record a rectangle a run. A dot is drawn where a run holds it whole, a dash is
  cut to the run, and a wave is cut along its curve. The pattern counts from the start of the stretch,
  so it goes on past a tail in step.

`RuledStretch` holds a stretch with its runs, and `SpanDecor` keeps it beside the styles it was made of: a
second paint reads no outline, and a change of the text's colour reads them again. The decorations
over byte ranges (ADR-0310 §5) are found at each paint, as their stretches are.

### Consequences

- Good, because text reads as it does without its underline, in every style and script CSS names.
- Good, because the gap follows the font: a face with short tails is not broken.
- Bad, because the first paint of a decorated text reads outlines. For 1008 underlined characters at
  16 px it took about 0.85 of the time it took to lay them out more than a line that runs on, on the
  development machine; text without a decoration pays nothing.
- Bad, because an underline of a long text is a rectangle for each run and not for each line. They draw
  in one batch.
- Neutral, because pictures of underlined text change. `TextDecorationSkipInk::None` draws the old
  line.

### Confirmation

- `crates/flui-painting/tests/skip_ink.rs`: `an_underline_leaves_the_ink_that_crosses_it_free` (against
  the glyphs' own bitmaps: slanted, thick, centred, cut), `a_line_is_whole_where_it_is_asked_to_be`,
  `letters_that_are_all_tails_keep_a_line`, `a_thick_line_runs_on_under_letters_without_a_tail`,
  `a_line_runs_on_under_scripts_set_close_to_it`, `every_style_leaves_a_tail_free`,
  `a_long_text_breaks_its_lines_as_a_short_one_does`,
  `leaving_glyphs_free_switches_at_the_midpoint`.
- `flui-engine` row `an_underline_leaves_paper_beside_a_tail` of `parley_runs_read_back`: the pixels.

## Pros and cons of the options

1. **Runs from the outlines.**
   - Good, because nothing below the painter changes and the runs are testable as numbers.
   - Bad, because an outline is read on the UI thread.
2. **A mask or a distance field in the engine.**
   - Good, because the gap could follow the shape of the tail.
   - Bad, because it needs an op that joins a line to a paragraph, a pass or a sampled field for each
     line, and a reach the damage model has to learn; and typography cuts the line straight.
3. **A clip for each glyph.**
   - Good, because every style is cut by one mechanism.
   - Bad, because a clip a letter is a clip state and a batch a letter, and it leaves crumbs and
     vanished lines, which it cannot see.
4. **A list of letters.**
   - Good, because it costs nothing.
   - Bad, because it is wrong for an italic `f`, a `Q`, a comma, and every other script.

## More information

- CSS Text Decoration Module Level 4, `text-decoration-skip-ink`: the initial value is `auto`, lines
  should not be interrupted for Han, Hiragana, Katakana, Bopomofo and Hangul, and a small distance is
  skipped on either side of the outline: <https://www.w3.org/TR/css-text-decor-4/>.
- Chromium at `3d369ccc3b7a`, `third_party/blink/renderer/core/paint/text_painter.cc`,
  `TextPainter::ClipDecorationLine`: half a pixel off the band, the thickness up to 13 px on each side,
  one `ClipOut` a glyph.
- Skia at `b40b3aa5e6ef`, `src/core/SkGlyph.cpp`, `SkGlyph::ensureIntercepts`: one interval a glyph,
  kept with the glyph by its band.
