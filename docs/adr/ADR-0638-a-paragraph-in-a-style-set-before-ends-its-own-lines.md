# ADR-0638: A paragraph in a style set before ends its own lines

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Supersedes:**
  [ADR-0637](ADR-0637-a-label-in-a-style-set-before-has-its-letters-shaped-alone.md) §3 only (that a text whose
  line leaves its box, one with a ligature and one over 256 bytes are Parley's);
  [ADR-0533](ADR-0533-a-text-on-one-line-is-kept-as-its-glyphs-until-a-narrower-box-asks-of-it.md) §2 and §3 only
  (that a label has one line, and that a narrower box always has its text shaped again)
- **Related:**
  [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  (lines are counted from sums), [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (Parley shapes)
- **Sources:** `parley` 0.14.0 `src/layout/line_break.rs` (`edge_is_unsafe_to_break`, `reset_line`,
  `overflows_once_reshaped`, `finish_line`), `src/layout/alignment.rs`; `parley_engine` 0.14.0
  `src/shape/shaped_text.rs:604`; `harfrust` 0.16.2 (`GlyphInfo::unsafe_to_break`)

## Context and problem statement

A label in a style met before has its letters shaped alone, and a paragraph that wraps does not: its 200
letters take 43 µs where the letters themselves take about 8. A page of 1000 orders with messages opens with 550 such
paragraphs, which are more than half of what it costs. A resize is worse for a label: the first box that
ends its line has the text shaped again.

Can a paragraph in a known style be set without Parley, with no answer changed?

## Decision drivers

- No visible difference, bit for bit: where each line ends, where each glyph stands, what a caret answers.
- One rule for where lines end, whoever shaped the text.
- A caret query and a painting have no font context, so what is kept answers them alone.
- What is not certain goes to Parley.

## Considered options

1. The label of the whole text, with what the shaper says of each place a line may end, and the table of sums
   ADR-0491 counts lines from.
2. Parley's layout, built from our letters.
3. Each line shaped alone, as it is ended.
4. A cache of what Parley finds for a word.

## Decision

Chosen option: 1, because it adds no second breaker: the table is the one every other paragraph is counted
from, and only how it is filled is new.

§1. **The shaper says what a line edge changes.** `harfrust` marks each glyph before which a text may not be
parted without shaping both sides again (`unsafe_to_break`), which is the mark Parley reads. `Letter` keeps it.
A table read from a layout learns the same from two breakings of a copy; this one is filled in one walk
(`LineEnds::of_steps`).

§2. **A label has its lines counted.** A box that ends its line has them found in that table, and
`LabelRow` is what painting and the queries read of each: a range of the letters, where it starts and how
far down it is. The letters are shared by every box the text is asked in, and nothing is copied for a line. Where a line
starts and how far its white space hangs are computed in the order Parley does it, which rounds alike.

§3. **An edge that changes the space before it alone is counted, one that changes a letter is Parley's.** In Roboto
an edge before a `T`, a `Y` or a `Т` after a space is marked, since the face sets the space closer. Parley shapes
the letters on both sides of it again, from the last place before it that is not marked to the first one after it. So does
`LetterShaper::edge_spaces`, once for a text that may wrap. Where the letters come out as they are in the text, and the space alone
another width, the label keeps that width (`EdgeSpace`), and a line that ends there hangs by it. The glyphs
Parley shaped again are a run of their own, whose pens are added up apart; `RowRuns` has the same sums. Any other marked
edge, and a word wider than its box, which is parted, has the text shaped by Parley as before.

§4. **The letters of a ligature are letters.** The first has the glyph and all of its advance, and each
of the others an even share, as Parley shares it out. A line that may end inside one, and a ligature
that synthetic bold sets wider, are Parley's.

§5. **A paragraph teaches too.** A style is learnt from the second text in it, on one line or on several: Parley's
lines are put on one again in a copy, and a style no text of the first four tells of is not asked again. A text set in a known style is at most 2048 bytes long.

### Consequences

- Good, because a new paragraph of 200 letters takes 17 µs in place of 43, and a page of 1000 orders opens its messages in
  73 ms in place of 104.
- Good, because a label in a known style, and a paragraph, is moved to another width without a shaping.
- Good, because a paragraph holds 8 bytes a letter where a layout holds some 50.
- Bad, because how Parley rounds the place of a line is written here a second time; the tests below hold the
  two equal.
- Bad, because a text with a hard break, an ellipsis, justification, or hyphens still costs what it did.
- Good, because a frame of a resize of that page takes 8.0 ms in place of 9.8.
- Neutral, because a label with a kerned space pays for two short shapings though no box may ever end its line there.

### Confirmation

- `a_paragraph_in_a_known_style_answers_as_parleys_does`: an English text, a Russian one and one of kerned capitals in four
  styles, under six rules in one and two in the others, at 44 widths, set there and moved there from the width before, against Parley's: every answer
  ADR-0533 compares, bit for bit.
- `what_a_style_does_not_tell_is_parleys` has a text for the rules left; the ligature that synthetic bold sets wider is
  in the test before it.
- `dashboard_page_messages_1000` holds the instructions.

## Pros and cons of the options

### 1. The letters, the marks and the table of sums

- Good, because the table, its widths that keep the lines and the balancing over it serve it as they stand.
- Bad, because a marked edge that changes a letter is left to Parley.

### 2. Parley's layout from our letters

- Good, because nothing else would change.
- Bad, because Parley has no way in for shaped text, and its tables are most of what a paragraph costs in memory.

### 3. Each line shaped alone

- Good, because no edge is special.
- Bad, because a resize shapes, and a line shaped alone rounds its sum otherwise than the one Parley corrects.

### 4. A cache of words

- Bad, because ADR-0637 turned it down: a kern over a space is lost, and letters are the cheap part.

## More information

Half of what is left is `harfrust`, and a sixth the places a line may end (`icu_segmenter`).

A first version left every marked edge to Parley. At 5 to 12 of 44 widths an English or a Russian text of some 130
letters had a line end at one, so nearly every message of the page did at some width of a resize, and the resize took a fifth longer than
before this record.
