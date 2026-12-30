# ADR-0581: A balanced text is broken as in the narrowest box with as many lines

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md) (a paragraph taken to another width by sums),
  [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  (which lines an ellipsis cuts)
- **Revised:** 2026-12-30: ideographs are no longer among the texts sums do not tell (§3, ADR-0491 §1)
- **Sources:** read 2026-12-29: CSS Text 4 (`text-wrap-style`), `w3c/csswg-drafts@1c71e1c2`;
  `chromium/chromium@0d74d3e9` (`paragraph_line_breaker.cc`); `mozilla-firefox/firefox@4f8f3070`
  (`nsBlockFrame.cpp`); `androidx/androidx@a011884c` (`LineBreak.android.kt`); parley 0.14.0

## Context and problem statement

A heading of two lines often has one word on the second. FLUI's text took a `bool`: lines break where the box
has no room, or do not break. An author who wanted even lines wrote a hard break, which is wrong in every other
box and language. How does a text ask for lines of about one length, and where are they broken?

## Decision drivers

- A heading takes no more lines than it did, so nothing below it moves.
- The lines depend on the text and the box alone, not on the boxes the text was in before.
- A window dragged wider or narrower costs a balanced text no shaping, as it costs any other (ADR-0491).
- One setting says where lines end: two that contradict each other cannot be written.

## Considered options

1. The narrowest width that has as many lines, found by halving
2. The breaks of least total cost over all lines, as TeX finds them
3. Width taken off a step at a time until a line more appears
4. A second flag beside `wrap`

## Decision

Chosen option: 1.

### §1. One value says where lines end

```rust
// flui_painting::typography
#[non_exhaustive]
pub enum TextWrap {
    #[default]
    Wrap,
    NoWrap,
    Balance,
}

Text::new("A heading of some words").wrap(TextWrap::Balance)
```

`Text`, `RichText`, `RenderParagraph`, `TextPainter` and `ParagraphSpec` take it in place of their `bool`.

### §2. The width

A text of two to ten lines, all of which its box shows, is broken as in the narrowest box that has as many
lines. The width is a multiple of half a logical pixel, no less than the widest word, so every box with as many
lines finds the same one, whichever came first. Where only the box itself has as many, the text is broken at
it. The paragraph is as wide as its widest line, and its alignment places the lines in the box it was given.

These stay as `Wrap` breaks them:

- a text of more lines, one some of which `max_lines` or an ellipsis leaves out, and one with a word wider than
  its box; the count is of the whole text, hard breaks included;
- one whose lines end at hard breaks alone, which no narrower box could even;
- one whose balanced lines would be higher: two large words on one line, parted, make two lines as high. A box
  with as many lines that has them parted already balances the text, so here the lines depend on the box.

An ellipsis cuts a text whose lines as `Wrap` breaks them are higher than its box, also where balanced ones would
be lower. So a text of several sizes that is balanced is laid out again in a box of another height.

### §3. The search

A narrower box has as many lines or more, so halving finds the width in about ten steps. The first layout, the
first box that moves the lines, and any for a text whose lines sums do not tell (two sizes on a line, soft
hyphens) ask Parley's breaker for each step. After that the sums of ADR-0491 count the lines,
and nothing is shaped or broken. The boxes known to have the same lines then reach from the balanced width to
the width where a line of `Wrap` would take one more word, so most steps of a drag search nothing.

### Consequences

- Good, because a heading's last word seldom stands alone, in every box and language, and the heading takes no
  more room.
- Good, because a text that does not ask pays nothing.
- Bad, because the first layout of a balanced text breaks it about ten times, and so does each box that moves
  the lines of a text sums do not tell.
- Bad, because one narrow paragraph of a text with hard breaks keeps its lines as they were where another needs
  the width: the width is of the whole text.
- Bad, because the last line may still be shorter than the others, a single short word where the one before it
  is long: the width is the least, and not the cost of each line.

### Confirmation

In `crates/flui-painting/tests/text_wrap.rs`:

- `balanced_lines_are_as_many_and_as_short_as_they_can_be`, `balanced_lines_stay_while_the_box_has_as_many`,
  `some_lines_are_not_balanced`, `balanced_lines_are_no_higher`, `a_lower_box_balances_as_a_fresh_layout_does`,
  `a_text_an_ellipsis_leaves_whole_is_balanced` and
  `balanced_lines_are_aligned_in_their_box` hold §2, for texts whose lines sums tell and for those they do not.
- `a_dragged_heading_is_balanced_by_sums` and `a_dragged_balanced_text_is_what_a_fresh_one_is` hold §3.

`any_text_dragged_lays_out_what_a_fresh_one_does` (`tests/text_rewrap.rs`) compares balanced texts dragged
through random boxes with fresh ones.

## Pros and cons of the options

### 1. The narrowest width that has as many lines

Chromium halves over the available width in this way, and gives up on a text with a forced break or of more lines
than a fixed limit.

- Good, because each step is a line count, which FLUI has as a sum.
- Good, because the lines stay the ones a plain breaker ends, which every query of a paragraph knows.
- Bad, because it evens the widest line alone.

### 2. The breaks of least total cost

Android's balanced strategy, which Compose's `LineBreak` names, weighs all lines together.

- Good, because the best break is found for each line, also in a long paragraph.
- Bad, because Parley ends lines at a width, and each break would be imposed on it; a heading of two or three
  lines comes out the same or a word apart.

### 3. Width taken off a step at a time

Firefox insets the block by steps and lays it out again.

- Good, because it needs no more than a layout.
- Bad, because each step is a layout of the block.

### 4. A second flag beside `wrap`

- Good, because no caller of `wrap` changes.
- Bad, because a text that is balanced and does not wrap can be written and means nothing.
