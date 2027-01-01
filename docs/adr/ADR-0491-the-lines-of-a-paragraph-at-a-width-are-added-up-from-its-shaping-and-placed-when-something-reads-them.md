# ADR-0491: The lines of a paragraph at a width are added up from its shaping, and placed when something reads them

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §1's clause that one Parley layout answers a paragraph's size: the size at a new width comes from sums
  over its shaping, and a layout holds its lines once something reads where they stand
- **Superseded-by:** [ADR-0627](ADR-0627-the-words-of-a-script-without-spaces-are-told-by-dictionaries-a-feature-brings.md)
  §2, for §1 only (its exception for a script whose words are looked up in a dictionary)
- **Superseded-by:** [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  for §2's clause that a paragraph an ellipsis cuts at the new width is shaped again;
  [ADR-0533](ADR-0533-a-text-on-one-line-is-kept-as-its-glyphs-until-a-narrower-box-asks-of-it.md)
  for a text on one line, held as its glyphs: the first width that ends the line shapes it once more
- **Superseded-by:** [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md) §3,
  for §1's list of texts for which no table is made only: a text that holds an inline box is on
  it.
- **Related:** [ADR-0065](ADR-0065-painting-owns-shaping-text-crosses-the-display-list-shaped.md)
  (what is painted is what was measured),
  [ADR-0114](ADR-0114-paragraph-allocation-line-alignment.md) (lines align in the allocated box),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (a hidden paragraph is asked for its ink and not drawn),
  [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
  (each block of a long text is such a paragraph)
- **Revised:** 2026-12-30: a line that ends inside a word is added up where an edge there changes no cluster
  (§1, §2), and a measure of span backgrounds and decorations places no line (§3, §4);
  2027-01-01: Confirmation names `tests/text_rewrap.rs` and `tests/text_counted_lines.rs` directly
- **Sources:** `parley` 0.14.0 `src/layout/line_break.rs` (`BreakLines::break_next`,
  `break_next_with_length`, the `Reshaper` each `Layout::break_lines` makes);
  `chenglou/pretext@6ed1edd2` `README.md:32` (`prepare()` measures segments once and `layout()` is "pure
  arithmetic over cached widths");
  `pop-os/cosmic-text@c24886c2` `src/shape.rs:2393` (a line is filled by adding the widths its words
  keep, "in the same order used to compute the final width");
  `chromium/chromium@823608ea`
  `third_party/blink/renderer/platform/fonts/shaping/shaping_line_breaker.h` (a line's edge is
  shaped again unless HarfBuzz marks it safe to break);
  `google/skia@837be28d` `modules/skparagraph/src/ParagraphImpl.cpp` (`ParagraphImpl::layout`: a new
  width keeps the shaping and does "EVERYTHING ELSE again")

## Context and problem statement

A window dragged wider lays out every paragraph of a page at a new width on every frame. The shaping
is kept, so what a width costs is the breaking. Parley's walks every cluster of the text, starts a
reshaper that reads the face again at the first line edge the font kerns across, and places every line
it broke. A paragraph out of view is not drawn (ADR-0490), so nothing reads where its lines
stand: layout needs its size, and the paint needs the box it inks in.

On the dashboard scenario (300 cards of wrapped text, 60 widths, about ten cards in view) laying text out
again takes 1,467M of the 2,554M instructions of the whole run.

What does a paragraph have to compute at a new width, for its size, its painting and its caret to be
the ones a fresh layout gives?

## Decision drivers

- A width costs what its answer needs: a size for a paragraph nobody sees, places for one that is
  read.
- One paragraph has one size. Whether its lines were added up or broken by Parley, its size is equal
  to the bit, or a page laid out twice at one width would move.
- A text laid out in a box as wide as it says it is does not wrap.
- The breaking rules stay Parley's (ADR-0416): FLUI answers what Parley would, and asks it where it
  cannot tell.
- No allocation per width for a paragraph nobody reads, no lock, and no more room in a painter than it had:
  a render object holds one for every paragraph of the tree.

## Considered options

1. How far each cluster moves the pen and where a line may end are kept with the shaping, a width's
   lines are added up from them in the breaker's own arithmetic, and Parley places them when something
   reads where they stand.
2. As 1, with the distance from the start of the text kept for each place a line may end, a line's
   width the difference of two of them, and a tolerance for what the two sums differ by.
3. Parley breaks at every width, with a range of widths known to move nothing kept beside the
   lines.
4. Parley changes: `break_lines` takes a reshaper to reuse, or measures without placing.
5. FLUI breaks and places the lines itself, from Parley's clusters.
6. The height is estimated out of view and corrected when the paragraph comes in.

## Decision

Chosen option: 1, because a paragraph out of view costs an addition a cluster and nothing else, and the
sums are the ones Parley makes when it is asked, so no rule has to reconcile them.

### §1 A shaping keeps where its lines may end

`LineEnds` (`crates/flui-painting/src/parley_text/line_ends.rs`) lists, in text order, each place a line
of the shaping may end: every soft opportunity `icu_segmenter` finds with the options Parley's analysis
uses, every hard break, and the end of the text. For each it holds how many clusters, characters and
bytes lie before it, and how many clusters lie before the whitespace that hangs there. Beside them it holds
by how much each cluster moves the pen, in the `f32` Parley adds up.

It is read once per shaping, at the second width that moves the lines. Parley breaks them at the first: a
paragraph is often measured at one width and laid out at another, and stays there, and reading the table
costs a copy of the layout and two breakings of it, or three where a line may end inside a word. It is read in that copy, which is then dropped: from a
layout broken at hard breaks alone, where no edge has been shaped again, and then from one with every word
on a line of its own, in a box as wide as that word's sum. The table is kept when Parley breaks each word
off there with clusters as wide, to the bit, as they are among the others. A shaping the cache shares
keeps one table for every paragraph that holds it, and counts it in the size of what it keeps.

A place inside a word, after a hyphen or a zero-width space or between ideographs, is clean where the clusters around
an edge there are as wide as they are among the others. That is found once too: Parley breaks the
text at every place, and the two pieces on either side of each are compared to the bit
(`LineEnds::find_clean_edges`). The pieces past the next one are for a face that sets a letter by the two before
it or past it; a rule of a face that reaches farther than that is not seen. A soft hyphen is never clean, since
a line that ends with one shows a hyphen.
Ideographs are clean in a face that does not set them closer to each other, so a line of them is added up like any.

No table is made, and Parley breaks the lines at each width, for text

- whose words change at a line's edge: a face that places a letter by what stands past the space beside it;
- with a cluster that moves the pen back, so that a longer line can be the narrower one, or by several
  glyphs of its own, whose sum rounds by the order it is taken in;
- whose lines may end inside a ligature;
- that holds a script whose words are looked up in a dictionary (Thai, Lao, Khmer, Burmese and the scripts
  beside them): Parley has one where any crate of the application turns `parley/complex-scripts` on;
- whose lines are not all as tall: its spans set several line heights, sizes or fonts, or a span of hard
  breaks alone has a style of its own.

### §2 The lines of a width are a walk of additions

`LineEnds::lines_at` adds each line up as Parley's breaker does, cluster after cluster from the line's own
start in `f32`, and ends it at the last place whose text before the hanging whitespace fits. The two agree
to the bit on what fits, so there is no tolerance and one threshold: a line fits a box as wide as its sum.
A paragraph's width is the sum of its widest line whichever path found the lines (`lines_reach`), and a text
laid out in a box as wide as it says it is has the lines it said it has.

It answers how many lines there are, how many are kept, how far the widest reaches, and the range of widths
that has the same ones: from the widest line that fits to the last width before one more word fits a line. A
width in that range is not even walked. The height is the number of kept lines times the first line's box,
summed as Parley sums it.

It answers `None`, and Parley breaks the lines at that width, where

- a word is wider than the box and is cut, or all before it on its line has no width: Parley ends no line
  before its pen has moved;
- a line ends inside a word at a place that is not clean (§1): the cluster at the edge is shaped again on its own
  there and may come out wider. After a space only the space changes, and it hangs.

A paragraph an ellipsis cuts at the new width is shaped again, and a justified one is broken by Parley, since
its clusters are stretched.

`lines_reach` tells the sum of a line Parley broke too. A run's own advance is added up as the breaker does, the
space at the line's end included, and the sum before that space is read back off the two where one `f32` alone
rounds to it (`before_last`). A line of several runs, or one that ends in other whitespace, is added up again,
over Parley's clusters. The advance of the line itself does not serve: where the font kerns the space to the
letter past the edge it is corrected for the space shaped again, which rounds to a neighbour of the sum.
The width of a justified line, or of one with other whitespace at its end that §1 makes no table for, is no
sum of the breaker's: `lines_reach` rounds it up by 2⁻¹⁴ of itself, no further than the box the line fits.

### §3 The lines are placed at the first read

A paragraph whose lines were counted holds the count and not a layout. `ParagraphLayout::parley_lines` is the one
way to the lines' places, for a painting, a caret, a hit test, a line's metrics; it breaks a copy of the
shaping's layout into the counted lines (`BreakLines::break_next_with_length`, and `break_next` for a
line that ends the text or at a hard break) and keeps it.

A paragraph that was read since its last width is placed at once when the next width moves its lines, in
the layout it owns, once what was painted of the lines before is dropped. It counts its lines first and lets go of
the count when Parley has placed the last of them, so a panic between the two leaves a paragraph of the new
width whose places are asked for again. A paragraph in view is read every frame, so it copies its shaping
once, at the first width of a drag, where a frame moves its lines once (a block of a long text that its box
aligns is placed when the box is known), and one out of view never does: a measure is told where its glyphs,
backgrounds and decorations can be without the places of its lines (§4), but for the gradient named there. A block of a
[`LongTextPainter`](../../crates/flui-painting/src/text_painter/long_text.rs) with a background or a decoration
is placed by its measure too.

### §4 The ink of counted lines is a box that holds the painted one

ADR-0490 asks a hidden paragraph for its ink. Counted lines answer by arithmetic: from the first line's
baseline to the last's, across the widest line where its alignment puts it in the box, grown by how far any
glyph of the shaping inks around its pen and by the whitespace that may hang past a line's end. It is never
less than what a painting inks, and it is more by an em at most, by the whitespace lines end with, and by
lines at either end that hold no ink. A child is left out only where that box is hidden, and one whose
box shows is painted and kept by its exact reach, so the scene does not depend on which was asked.

What is drawn beside the glyphs is measured the same way: the backgrounds of spans within the boxes of the lines,
and their decorations within how far a line of the faces the text is shaped in reaches from a baseline, whatever
its style (`ParagraphLayout::room_beside_glyphs`). A measure that does read the places, of lines a layout
already holds, does not count as a read at the next width (`ParagraphLayout::read_once`), unless no box answers for
it there either: a gradient over a text with an indent, or with white space before a hard break, is placed by its
own lines, and those are placed at each width as a paragraph in view has them.

### Consequences

- Good, because the run of the dashboard scenario takes 1,342M instructions where it took 2,554M, and a
  quarter of the allocations. Opening the page costs what it did.
- Good, because a long text laid out in blocks (ADR-0492) has the blocks out of view counted too: a drag of
  the edge of a field that holds a book places the lines on screen.
- Good, because a painter takes no more for it: the lines' baselines and whether any was dropped are read
  from the layout and no longer copied beside it.
- Bad, because the table is a second statement of where lines may end. Parley's segmenter options are named
  in one function (`line_segmenter`), the words are checked against Parley's breaker as the table is read,
  and a property test compares the two over random text; an opportunity a Parley upgrade adds inside a word
  is what only that test sees.
- Bad, because a paragraph in view is placed by Parley at each width that moves its lines, with a reshaper that
  Parley makes anew and that allocates.
- Bad, because a paragraph that was counted and is then read holds two layouts until a width moves its lines
  again: its shaping's, with the lines of an earlier width, and the copy with its own. A read does not change
  a paragraph, which crosses threads, so the first cannot be placed instead without a lock.
- Bad, because the text of §1 and §2 that Parley breaks costs what it did, out of view as well as in it
  ([gaps](../gaps.md#text-parley-still-breaks-or-places-at-each-width)).
- Bad, because the second width that moves the lines of a text costs more than Parley's breaking of them: its
  layout is copied, and broken once whole, once a word a line and, where a line may end inside a word, once at
  every place it may.
- Neutral, because intrinsic widths, the shaping and the caret's rules do not change.

### Confirmation

In `crates/flui-painting/tests/text_rewrap.rs` and `crates/flui-painting/tests/text_counted_lines.rs`:

- §1 and §2: `any_text_dragged_lays_out_what_a_fresh_one_does` drags random text (words, every hard break,
  hanging and zero-width spaces, hyphens, marks, ideographs, kana, Thai, Hebrew and Arabic, one size and
  several, spacing, alignment, direction, a line limit) through random widths, its own among them, and
  compares size, lines, boxes and glyphs with a fresh layout at each; `a_dragged_layout_lays_out_what_a_fresh_one_does`
  does it for the cases named above and `words_a_line_edge_reshapes_lay_out_what_a_fresh_one_does` for a face
  that widens a letter after a space; `a_dragged_paragraph_is_broken_only_where_sums_do_not_tell_its_lines`
  counts the widths Parley was asked for the lines of; `a_second_move_reads_where_the_lines_may_end`;
  `an_end_two_pieces_from_a_kerned_letter_is_asked_of_parley`;
- §2: `a_text_fits_the_width_it_says_it_has`, for lines of over a thousand clusters whose advances no `f32`
  adds up exactly; `a_width_that_drops_lines_sets_the_ellipsis`;
- §3: `a_paragraph_nobody_reads_is_laid_out_by_addition` (no allocation, no breaking and no shaping over a
  drag that moves its lines), `lines_read_at_every_width_are_placed_in_one_layout`,
  `what_is_drawn_beside_the_glyphs_moves_with_the_lines`, `placed_lines_stand_where_a_fresh_layout_has_them`;
- §4: the same tests hold that the box measured contains the box drawn, and by how much;
  `a_measure_places_no_line_for_what_is_beside_its_glyphs` holds it for the backgrounds and for each style of
  a decoration in three thicknesses, and that a drag asks the heap for nothing;
  `a_measure_of_a_gradient_copies_no_layout` holds the one it does read;
- the size of a painter: `a_painter_holds_its_shaping_behind_a_pointer`;
- no test holds §3's order against a panic inside Parley, which no input is known to start.

`dashboard_messages_resize_*` in `perf/baseline/` holds the allocations of the drag, and the instructions of the
run are callgrind's. `resized_words`, `resized_ideographs` and `resized_links` hold a drag over a page of 1 000
paragraphs of plain English, of Chinese and of English with a link in each, and that the last two ask the heap
for less than two allocations a paragraph more than the first over all of its 60 frames.

## Pros and cons of the options

### 1. Steps added up in the breaker's order

- Good, because a line is wide by one definition, and what a paragraph says of itself is what the breaker
  compares.
- Good, because the places come from Parley, bidi reordering, alignment and hanging included.
- Bad, because a width walks the clusters and not the words alone: an addition each, where Parley's breaker
  keeps a state of its own for each.
- Bad, because two ways lead to the lines of a paragraph.

### 2. Distances from the start of the text

- Good, because a width costs a subtraction a word.
- Bad, because the difference of two sums is not the sum Parley makes. How far they are apart grows with the
  clusters on a line and not with its width, so any tolerance either wraps a long line in the box it asked for
  or accepts one that Parley, asked to place it, breaks in two.

### 3. A range of widths beside Parley's breaking

- Good, because it adds no rule of FLUI's own.
- Bad, because the widths that do move the lines cost as before, twice where the range is searched for by
  breaking at trial widths, and in a drag over a page some paragraph moves at every width.

It stays for the text §1 and §2 leave to Parley.

### 4. Parley changes

- Good, because every user of Parley gains.
- Bad, because a breaking that reuses its reshaper still walks every cluster, and one that only measures is
  this table, upstream. The first is worth proposing: it is what a paragraph in view still pays.

### 5. FLUI places the lines itself

- Good, because the cases §2 leaves to Parley (a hyphen the face kerns) would be FLUI's to settle.
- Bad, because bidi reordering, alignment, justification, hanging whitespace and reshaping at an edge would
  each be written a second time, against ADR-0416.

### 6. An estimated height

- Good, because it costs nothing at all out of view.
- Bad, because the scroll extent and every position below the paragraph move when the estimate is
  corrected: a scrolled page jumps under the pointer.

## More information

Pretext does this for the browser, which has no API for the lines of a text at a width. It measures the
segments of a text alone and takes the kerning with a space back by engine profile; the table here is read
from one shaping of the whole text, so its kerning is in it. Blink and Skia keep the shaping and break again
at each width; Blink skips the reshape where HarfBuzz marks the edge safe to break, which `harfrust` reports
and Parley 0.14 does not expose. The table asks Parley to break the text at each such edge instead, once per
shaping. The mark would spare it that and the breaking a word a line of §1.
