# ADR-0503: A text that does not fit hides a range of its line, and an ellipsis stands in its place

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §1's clause that the ellipsis is shaped into the last kept line,
  [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  §2's clause that a paragraph an ellipsis cuts is shaped again,
  [ADR-0282](ADR-0282-links-in-selectable-text-hold-their-own-runs.md) decision 5's clause that a stretch an
  ellipsis cuts publishes nothing,
  [ADR-0309](ADR-0309-every-text-paint-attribute-crosses-the-display-list.md) §2's clause that the ellipsis has the
  background and the shadow of the span it follows,
  [ADR-0310](ADR-0310-a-text-decoration-is-drawn-where-its-font-puts-it.md) §3's clause that it has the decoration
  of that span, and
  [ADR-0079](ADR-0079-keyboard-activation-and-focus-for-assistive-technology.md)'s clause that a link an ellipsis
  cut has nothing to announce
- **Related:** [ADR-0065](ADR-0065-painting-owns-shaping-text-crosses-the-display-list-shaped.md) (what is
  painted is what was measured), [ADR-0114](ADR-0114-paragraph-allocation-line-alignment.md) (lines align in
  the allocated box), [ADR-0214](ADR-0214-selection-area-text-runs.md) (the runs assistive technology reads)
- **Revised:** 2026-12-24: the ellipsis takes the root's fill, a colour or a gradient (ADR-0509).
  2026-12-29: `wrap` takes a `TextWrap`, no longer a `bool` (ADR-0581).
  2026-12-29: the ambient overflow is that of a `DefaultTextLimits`, and `TextCut` tells of a cut.
- **Sources:** [CSS Overflow 4](https://drafts.csswg.org/css-overflow-4/) §4.1 and §4.2 (the ellipsis has the
  block's style and no line height of its own, a cut word is "still shaped as if the word were not broken",
  "selecting the ellipsis should select the ellipsed text", an ellipsis without room is clipped);
  `chromium/chromium@c067a47d` `third_party/blink/renderer/core/layout/inline/line_truncator.cc:144`, `:200`
  (the kept text is a slice of the shaping, the ellipsis is shaped apart);
  `google/skia@837be28d` `modules/skparagraph/src/TextLine.cpp:580` (`createEllipsis`: clusters are taken off
  until the ellipsis fits); `aosp-mirror/platform_frameworks_base` `core/java/android/text/Layout.java`
  (`getEllipsisStart`, `getEllipsisCount`: what is hidden is a range of the text's characters, in their order);
  `pop-os/cosmic-text@c24886c2` `src/shape.rs:2330` (a limit in lines or in height, a cut at the start, in the
  middle or at the end); `androidx/androidx@3b716fc4`
  `compose/ui/ui-text/src/commonMain/kotlin/androidx/compose/ui/text/MultiParagraph.kt:53` (the box's height
  tells how many lines are kept); `parley` 0.14.0 `src/layout/line_break.rs:1649`
  (`BreakLines::break_next_with_length`); defects: Flutter
  [15465](https://github.com/flutter/flutter/issues/15465), [18761](https://github.com/flutter/flutter/issues/18761),
  [34346](https://github.com/flutter/flutter/issues/34346), [116790](https://github.com/flutter/flutter/issues/116790),
  WebKit [164999](https://bugs.webkit.org/show_bug.cgi?id=164999),
  [187938](https://bugs.webkit.org/show_bug.cgi?id=187938),
  [29968](https://bugs.webkit.org/show_bug.cgi?id=29968)

## Context and problem statement

A label in a table, a tab or a list row is often longer than its place. An application can limit how many lines
a `Text` has and nothing else: the ellipsis `TextPainter` sets has no caller above `flui-objects`, and nothing
reads the `TextOverflow` that `flui_painting::typography` exports. So a name that does not fit stops at a word
with nothing to say that it goes on, or runs over what stands beside it.

The ellipsis there is costs more than the text. `TextContext::ellipsize` appends it to the kept text and shapes
the two as a new paragraph, to see whether they fit: four to five shapings for the first layout of a cut label,
three or more for each width a window is dragged through. The text itself does not change and is shaped once.

What does a paragraph do with the text its box cannot show, who asks for it, and what does it cost at a new
width?

## Decision drivers

- A width shapes nothing where a text may be cut (ADR-0491). A column of cut labels is dragged at the cost of one of whole labels.
- One decision per cut. What a paragraph says of its size, its kept text and its glyphs comes from one place,
  whether its lines are placed or only counted.
- The reader is told that there is more, and what is shown fills the place there is.
- The text left out is not lost: assistive technology reads all of it and a copy of a selection holds it.
- Scripts that join, reorder or run right to left are cut correctly, not by the rules of Latin text.

## Considered options

1. The line stays whole, a range of its clusters is hidden, and an ellipsis of the paragraph's own style stands
   where the range stood.
2. The kept part is a line Parley ends after so many characters, and the ellipsis is set beside that line.
3. The kept text and the ellipsis are shaped together as a new paragraph, as now, with a better first guess.
4. What the edge of the box cuts is hidden, in the order the eye meets it, as CSS does.
5. The ellipsis is inserted at the line's edge by the reshaper that joins a hyphen to its word.
6. Nothing is cut: the line fades out under the edge of the box, by its paint.

## Decision

Chosen option: 1, because the cut is an addition over advances the shaping holds: nothing is shaped or set
again, so the count that sizes a paragraph is the cut its painting has, and the order of the line stays Parley's.

### §1 What an application asks for

```rust
/// What a text does with what its box cannot show.
pub enum TextOverflow {
    /// It is painted past the edge of the box.
    #[default]
    Visible,
    /// It stops at the edge of the box, in the middle of a glyph if need be.
    Clip,
    /// The end of the text is left out, and an ellipsis stands for it.
    Ellipsis,
    /// As `Ellipsis`, but it is the start of a line that is left out: a path keeps its file.
    StartEllipsis,
    /// As `Ellipsis`, but it is the middle of a line: a file name keeps its extension.
    MiddleEllipsis,
}

Text::new(title).overflow(TextOverflow::Ellipsis)
Text::new(path).wrap(TextWrap::NoWrap).overflow(TextOverflow::MiddleEllipsis)
```

This is `flui_painting::typography::TextOverflow`, rewritten: `Fade`, which nothing draws, goes, and the default
is what every text does today. `Text` and `RichText` take `overflow` and `wrap` (ADR-0581), `Visible` and
`TextWrap::Wrap` where they are not set.

`TextPainter` owns both. It is told that a text does not wrap and how wide its box is, so a layout, a dry one
and an intrinsic height answer alike; `RenderParagraph` hands its constraints over and keeps no rule of its own.
Its `with_ellipsis` and `without_soft_wrap`, and the painter's string, go: the ellipsis is `…` in every script.

Whatever a value other than `Visible` lays out past its box is clipped there: a longer or a higher line than the
box, an ellipsis wider than it, and the white space a line ends with where a background or a selection shows it.
A paragraph that fits is not clipped. Under a clip a press beside the box finds the text of the box nearest to
it, or that of another text nearer still, never a line laid out below the box. The handle of a selection's end
hangs from what is shown of its line, at the side of the box where that side cuts the character the end is
beside, and is hidden where nothing of the character is shown. The ring of a focused link stands around its
glyphs and is not cut.

### §2 How many lines are kept

An ellipsis keeps as many lines as `max_lines` allows and as end within the box's greatest height, the last of
them as it is cut, and one at least. So a card with room for three lines shows three, with no number to keep in
step with its font size; Flutter keeps one there (15465). A line that ends less than a hundredth of a logical
pixel past the height is within it: a box as high as the parent worked out for three lines holds three.

The height is an input of the layout as the width is: the painter compares it, and a dry layout and a dry
baseline are given it. Only an ellipsis of a text that may have more than one line reads it. For any other text it
is no part of the shape cache's key, and an unbounded height is none, so the intrinsic height, the dry layout and
the layout of a label of one line, or of any text in a list that scrolls, are one entry.

### §3 What is hidden

The last kept line runs to its hard break, and in a text that does not wrap every line does. Such a line is cut
where it does not fit the box so, the white space that ends it aside, and the last one also where text follows
below it. Where only white space follows there is nothing to tell the reader: it is left out as a `max_lines`
without an ellipsis leaves it.

A text that wraps to fewer lines than are allowed is shown whole. Its box may still be narrower than one
character: each line then holds one and runs past it, the last no more than those above, and the box clips them.

Cutting a line hides one range of its text. The range starts and ends between grapheme clusters, never inside a
ligature, and holds the white space next to the ellipsis. What is kept is the longest that fits beside the
ellipsis, or nothing where not even one cluster fits: the ellipsis stands alone (34346).

- `Ellipsis` keeps the start of the line. Text below the last kept line is hidden with the end, and then the end
  goes whichever ellipsis was asked for: one mark says that all of it goes on.
- `StartEllipsis` keeps the end.
- `MiddleEllipsis` keeps a start and an end that grow by turns, each next cluster on the side that is narrower so
  far, the start first, until one does not fit. What it keeps at a width is part of what it keeps at a larger one.

White space that ends the line takes none of the room: a file name keeps its extension, whatever blanks follow it.
The hard break that ends a line is no part of its range, so a caret behind it is on the line below, unless the
text below is hidden with it. Nor is the carriage return before a line feed, which takes no room beside the
ellipsis: a line that is cut at its end stands alike before either break.

The clusters that are kept have the form and the order the whole line gives them. A letter that joins one that
is hidden keeps its joined form, as in a word that is broken without a hyphen. A cut word is filled up to the
ellipsis, so a long word after a short line leaves no gap (18761). The line has the height and the baseline of
what it shows, not of a larger span in the text it hides. As every line it is no lower than the paragraph's own
line box, which is that of the text the paragraph starts with, shown or not.

### §4 The ellipsis

It is one glyph run in the paragraph's own style, the root's, shaped with the paragraph and shared by the shape
cache, so a width never needs another and the labels of one style share one. It is held by every paragraph that
may be cut, whether or not it is now. No line changes its height or baseline for it (187938); a line that shows
nothing else has the box of the text it starts with. The least width a text with an ellipsis asks for has room for
the ellipsis, or for the whole text where that is narrower.

It has the place and the direction of the hidden cluster next to what is kept, in the order the whole line shows
its clusters in: of the first of the range or, where only the end of the line is kept, of the last. The hard break
that ends a line stands at the paragraph's own end of it, as the bidirectional algorithm has it. So the ellipsis
is where the text goes on:

- a right-to-left name in a left-to-right label shows its beginning with the ellipsis at the left of it, and a
  left-to-right name in a right-to-left label shows its beginning with the ellipsis at the right. Set at the
  paragraph's own end, it would stand beside the wrong letters (164999);
- a right-to-left label that is cut behind a Latin word or a number shows it at the left of the word, where the
  next right-to-left word stood. Set where the word itself reads to, it would stand between two words that are
  both shown.

It is painted in the root's fill, over the root's background, with its decoration and its shadow, and is part
of the one measured paragraph the display list carries (ADR-0416 §4): a recolour of the root, the ink box and
the damage hold it as they hold any run.

### §5 The text left out has a place

**The ellipsis is the place of the text it stands for.** To every reader it is one cluster that spans the hidden
range, and none has a rule of its own for a cut:

- a caret in the hidden text stands in the ellipsis, a hit on the ellipsis answers the nearer end of the range,
  and a selection that holds the range highlights the ellipsis and copies the text (29968). Two clicks on a cut
  word select the whole word;
- the runs a screen reader steps through (ADR-0214) hold every byte of the text that is laid out or stood for, and
  the label is the whole text, in a paragraph read by regions (ADR-0282) too.

Only what a pointer finds asks for glyphs. A link is focused, ringed and opened by those of them that are shown,
and a span shows its cursor over them; over the ellipsis there is no link and no cursor but the paragraph's. What
the edge of a box cuts off under `Clip` is not shown either. A link that is hidden whole, or cut off whole, is read
as text in the region it had, which keeps its key, so the regions behind it keep theirs.

`TextPainter::hidden_text` answers the ranges an ellipsis stands for, in order. What the edge of a box cuts under
`Clip` is laid out, and is not in it. A `max_lines` without an ellipsis leaves the text below it out of every
reader, as before.

### §6 A cut paragraph at another size

It holds the shaping of the whole text and its ellipsis, so it is taken to another box as any other (ADR-0491).
One function finds the hidden range of a line from its clusters in the order of the text: of each its advance, the
byte it starts at and whether a cut may stand before it. A ligature gives its advance at its first letter and none
at the others, before which no cut may stand. For a line that is counted the clusters come from a table of the
shaping, for one Parley broke from the line, read by the same code, so both give the same size, the same range and
the widths and heights that change neither. Where the lines are placed, Parley sets the whole line and the range is
taken out of it: placing decides nothing.

A cut line is aligned as wide as what it shows. It ends at a hard break, so justified text does not stretch it.

### Consequences

- Good, because a cut label is shaped once, and at a new width not at all; one that does not wrap is not even
  broken again.
- Good, because what sizes a label out of view is what it shows once it is read.
- Good, because the text shaped is always the paragraph's own: the rules that map an appended ellipsis back to
  the spans (`SpanSources`, a second shaping for the intrinsic widths of a cut text) go.
- Bad, because the ellipsis after a span larger or bolder than the root is as small and as light as the root.
- Bad, because a line that is read is set to its hard break though little of it shows: 25 µs for 7,600
  characters, where breaking them all takes 206 µs.
- Bad, because in a text whose lines sums do not tell (ADR-0491 §1) Parley breaks the lines above the cut at each
  width, as it does where nothing is cut.
- Neutral, because the text of a custom painter that asks for a line limit and an ellipsis now fills its last line.
- Neutral, because the ambient overflow and line limit are those of a `DefaultTextLimits`, which the style that a
  component gives its texts leaves in force, and a text tells its application that it is cut through a `TextCut`
  ([flui-widgets](../../crates/flui-widgets/ARCHITECTURE.md)).

### Confirmation

In `flui-painting`, `tests/text_overflow.rs`:

- `what_is_kept_is_the_longest_that_fits`: random text (joined, right-to-left, mixed, marks, ligatures, emoji,
  blanks at the end, hard breaks) at random widths with room for the ellipsis, against a search written for the
  test over the advances of the whole line: the longest start, the longest end, or the two that grow by turns. That
  the same text dragged there, read and unread, is what a fresh layout is, `any_text_dragged_lays_out_what_a_fresh_one_does`
  of `tests/text_rewrap.rs` holds;
- `a_cut_word_is_filled_up_to_the_ellipsis`: the lines above the cut stay, and a long word after a short one leaves
  no gap;
- `a_carriage_return_takes_no_room_beside_the_ellipsis`: in either direction, each alignment, with text below and
  without;
- `the_ellipsis_stands_where_the_text_goes_on`: a cut in a word, between two words and behind a number, in either
  direction under either, each value, each alignment, justified too;
- `a_cut_line_has_the_box_of_what_it_shows`: a larger span shown, hidden and cut, the ellipsis alone, and the lines
  below;
- `the_ellipsis_is_painted_as_the_root_is`: colour, a recolour, background, decoration, shadow, ink. It replaces
  `an_ellipsis_takes_its_spans_shadow_and_background` and `an_ellipsis_takes_its_spans_decoration`, which hold the
  rule this record reverses;
- `a_box_keeps_the_lines_it_is_high_for`: the line limit, one line at least, a height that rounds, a line and a
  break larger than the rest, a drag that hides and shows them, a move in height alone, a dry layout, only blanks
  below; and no height cuts a text of another value or is in its key;
- `the_ellipsis_is_the_place_of_the_hidden_text`: caret, hit, boxes, word, `hidden_text`, and the caret behind a cut
  line's hard break;
- `a_drag_of_a_cut_label_shapes_nothing`: each label is shaped once and the ellipsis for the first two of a style,
  nothing is at a width, and where sums tell its lines nothing is allocated while nobody reads it.

`tests/shape_cache.rs` holds that a height is in the key of a text alone that reads it
(`a_height_keys_only_a_paragraph_that_reads_it`).

In `flui-objects`, rows of `tests/harness/paragraph_overflow.rs`:
`paragraph_clips_only_what_leaves_its_box`, `paragraph_clips_the_blanks_that_show`,
`paragraph_opens_a_link_by_its_glyphs_alone`, `paragraph_reads_a_hidden_link_in_its_place`,
`paragraph_reads_its_links_again_for_another_overflow`, `paragraph_tells_the_links_its_box_shows`,
`paragraph_shows_its_carets_in_its_box`, `paragraph_is_cut_by_what_leaves_some_of_it_out`,
`paragraph_tells_whether_it_is_cut` and `paragraph_predicts_its_layout_in_a_low_box`. In
`flui-widgets`: a scenario per value of `TextOverflow` through `Text`, its label, its runs and
the text a selection area copies among them; `a_text_takes_the_limits_around_it`,
`what_is_built_from_a_cut_text_stands_while_it_is_cut`; `a_press_below_a_clipped_text_finds_the_text_there`,
`a_handle_past_the_edge_of_a_clipped_text_takes_no_touch`, `a_handle_hangs_from_the_shown_part_of_a_clipped_line` and
`an_area_s_toolbar_stands_over_the_shown_part_of_a_clipped_selection`. The perf scenario `cut_labels` drags a column
of 300 of them over 60 widths: a frame shapes nothing, and its baseline holds what the labels in view allocate where
their cut moves.

## Pros and cons of the options

### 1. A range of the line is hidden

- Good, because it is what Blink and Skia do, and CSS asks for the form of the letters it leaves.
- Good, because a cut at the start, in the middle and at the end are one rule, and each line stays one line to
  what reads it.
- Bad, because glyphs past the range move by its width: every reader of positions goes through the cut.

### 2. A line Parley ends at the cut

- Good, because the last letter takes its final form.
- Bad, because Parley shapes the edge again, which may come out wider: a second cluster goes, or not, only once
  the line is placed, and the size said before is wrong.
- Bad, because a cut at the start or in the middle is three of Parley's lines on one baseline, and a line of no
  character is none of them.

### 3. Shaped together

- Good, because the ellipsis is one more word of the text, for painting and for carets.
- Bad, because each width shapes the text again, and a guess that does not fit shapes it several times.
- Bad, because the paragraph then holds another text than it was given, which its size, its spans, its
  selection and its intrinsic widths must each undo.

### 4. What the edge cuts, in the order of the eye

- Good, because it is what a browser shows, and a right-to-left line shows the end of a left-to-right name, by
  which pages keep the file of a path today.
- Bad, because of a name in the other direction it hides the beginning, which tells it from the others.
  `StartEllipsis` says so where that is wanted.

### 5. The reshaper's insertion

- Good, because the ellipsis would be shaped in the context of the letter before it.
- Bad, because `parley` 0.14.0 gives no way to put such an edge into a layout, and its insertion takes no font
  fallback, so a font without `…` shows a box.

### 6. A fade

- Good, because a width costs nothing at all, and the line keeps every glyph.
- Bad, because the end of the text is unreadable where the place is small, and a reader in a hurry takes the fade
  for a shadow of the box.
