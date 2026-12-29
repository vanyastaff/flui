# ADR-0584: The lines of a text stand in by font sizes, and one of three names says which

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md) (a paragraph taken to another width by sums),
  [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  (a line cut by an ellipsis), [ADR-0533](ADR-0533-a-text-on-one-line-is-kept-as-its-glyphs-until-a-narrower-box-asks-of-it.md) (a label)
- **Sources:** read 2026-12-29: CSS Text 3 (`text-indent`), `w3c/csswg-drafts@1c71e1c2`;
  `androidx/androidx@a011884c` (`TextIndent.kt`); UIKit's `NSMutableParagraphStyle.firstLineHeadIndent`;
  parley 0.14.0 (`IndentOptions`)

## Context and problem statement

A book sets the first line of each paragraph in, and a list of sources every line but the first. An author of
FLUI had spaces for the one and nothing for the other: spaces are read aloud, copied and searched, and no width
of theirs is the one meant. How does a text say which of its lines stand in and how far?

## Decision drivers

- The text itself does not change: a selection, a caret and a screen reader see the words alone.
- What cannot be meant cannot be written.
- The indent follows the size of the text, the one a user sets in the system included.
- A window dragged wider or narrower costs an indented text no shaping, as it costs any other (ADR-0491), and a
  text without an indent pays nothing for the choice.

## Considered options

1. An enum of the three uses, each with a length in font sizes
2. A pair of lengths, for the first line and the rest
3. A length and two flags
4. An empty inline box at the start of a line

## Decision

Chosen option: 1.

```rust
// flui_painting::typography
#[non_exhaustive]
pub enum TextIndent {
    #[default]
    None,
    FirstLine(f32),
    EachParagraph(f32),
    Hanging(f32),
}

Text::new(chapter).indent(TextIndent::EachParagraph(1.5))
```

`Text`, `RichText`, `RenderParagraph`, `TextPainter` and `ParagraphSpec` take it.

### §1. Which lines

A hard break starts a paragraph. `FirstLine` moves the first line of the text alone, `EachParagraph` the first
line of every paragraph, and `Hanging` every line but those. The line stands in from the side its text starts
at, left or right, and takes its room from the box: a centred line is in the middle of what is left, and an
ellipsis cuts a line to it. The caret of an empty text stands where the first letter will.

### §2. How far

The length is in font sizes of the text's own style, after the sizing of the platform; a phrase of another size
changes nothing. A negative length, one that is no number and one too large for a coordinate are refused with
`TextLayoutError::InvalidIndent`: a line outside its box would be clipped by whoever clips the box.

### §3. The width of an indented line

Parley ends a line where it is wider than the box less the indent. The box a line needs is the least one for
which that holds (`parley_text/indent.rs`, `box_for`), and not the sum of the two, which rounds otherwise. The
sums of ADR-0491 break a line in the same difference, so a dragged paragraph has the lines a fresh one has. The
widths a text says it can have are wider than their sums by what they can round to.

### Consequences

- Good, because a book's page and a list of sources need no spaces and no box of their own.
- Good, because an indented paragraph is dragged through widths without a shaping.
- Bad, because an indented text of one line is not kept as a label (ADR-0533) and takes the memory of a
  paragraph.
- Bad, because a text of 1.5 ems at the first line and 0.5 at the others cannot be written. Nothing asked for
  one yet, and the enum can take a variant for it.
- Bad, because `LongTextPainter` has no indent: its paragraphs are laid out apart.

### Confirmation

In `crates/flui-painting/tests/text_indent.rs`:

- `an_indent_moves_the_lines_it_names`, `an_indent_is_from_the_side_the_text_starts_at`, `a_cut_line_stands_in`
  and `the_caret_of_an_empty_text_stands_in` hold §1.
- `an_indent_that_is_no_length_is_refused` holds §2, and `an_indent_grows_with_the_text`
  (`crates/flui-widgets/tests/text.rs`) that it follows the system's text size.
- `an_indented_text_fits_the_widths_it_says` and `a_dragged_indented_paragraph_asks_nothing_of_parley` hold §3.

`any_text_dragged_lays_out_what_a_fresh_one_does` (`tests/text_rewrap.rs`) compares indented texts dragged
through random boxes with fresh ones, and `a_label_holds_what_its_line_shows` (`tests/text_memory.rs`) holds
that a text without an indent keeps no more than before.

## Pros and cons of the options

### 1. An enum of the three uses

- Good, because each name is what a typographer calls it, and one length goes with it.
- Good, because font sizes need no conversion where the text is scaled.
- Bad, because an author who thinks in logical pixels divides.

### 2. A pair of lengths, for the first line and the rest

Compose's `TextIndent(firstLine, restLine)`; UIKit has `firstLineHeadIndent` beside `headIndent`.

- Good, because any two lengths can be given.
- Bad, because it does not say whether a paragraph after a hard break has a first line, and two styles of one
  use differ in which of the lengths is zero.

### 3. A length and two flags

CSS: `text-indent: 2em hanging each-line`, also as a part of the block's width.

- Good, because it is the best known, and Parley takes it as it is.
- Bad, because `hanging` without `each-line` hangs the first line of every later paragraph too, which is easy to
  write and seldom meant.

### 4. An empty inline box at the start of a line

- Good, because the line breaker needs to know nothing.
- Bad, because the text gets a character that is no word, and lines after a wrap cannot have one.
