# ADR-0533: A text on one line is kept as its glyphs until a narrower box asks of it

- **Status:** Implemented (2026-12-25)
- **Date:** 2026-12-25
- **Supersedes:** [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  for a text held as a label: the first width that ends its line, or a paragraph of the same text under
  other line rules, shapes it once more (§3)
- **Superseded-by:** [ADR-0637](ADR-0637-a-label-in-a-style-set-before-has-its-letters-shaped-alone.md) for §1 only
  (that a `Label` is always copied from a layout Parley has built),
  and [ADR-0638](ADR-0638-a-paragraph-in-a-style-set-before-ends-its-own-lines.md) for §2 and §3 only (that a label has
  one line, and that a narrower box always has its text shaped again)
- **Related:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (Parley shapes, and crosses no public path),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (a hidden paragraph makes no glyph list),
  [ADR-0503](ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)
  (an ellipsis cuts lines Parley holds)
- **Sources:** `parley` 0.14.0 `src/layout/data.rs` (`LayoutData`), `parley_engine` 0.14.0
  `src/shape/shaped_text.rs` (`ShapedText`) and `src/shape/data.rs` (`ShapedCluster`, 24 bytes a
  cluster); `servo-fonts` 0.1.0 `src/fonts/glyph.rs:37-71,216-253` (a glyph at its pen is one `u32`,
  any other stands in a table beside); Android `BoringLayout.java` (`isBoring`: a text with no
  break, no tab and no right-to-left character skips the general layout)

## Context and problem statement

A shaped text is held as Parley's whole `Layout`: seventeen vectors, 1.6 kB for a label of a few
letters. 0.9 kB of it is on the heap in twelve allocations, and most of the 664 bytes of `Shaping`
is the `Layout` itself. The dashboard of `tests/perf/dashboard_startup.rs` shapes 2.2 texts an order
row, so 3.5 kB of a row's 31.4 is tables that break lines and answer carets. Each text its scenarios
shape that has a glyph is one line of one left-to-right run whose clusters are one glyph at its
pen, seven of them on average.

What does `flui-painting` keep of such a text, so that a caret, a selection, a painting and another
box still answer as Parley would?

## Decision drivers

- Memory of a row: it held 31.4 kB against a bar of 22 (`docs/gaps.md`).
- A caret query has no font context: `TextPainter::caret` takes `&self`.
- A scroll shapes nothing (ADR-0490), and a text measured before its layout is shaped once.
- One implementation of carets, boxes, backgrounds, decorations and painting: a second one drifts.
- Which form holds a text changes no answer, bit for bit.

## Considered options

1. A record of the one line beside Parley's layout for the rest, behind one view of a kept line.
2. Drop the layout and shape again at the first query.
3. Pack every text into tables of our own, and break lines over them.
4. The record of option 1 with the places its line may end, so that a narrower box is counted from it.
5. Share the fixed parts of `Layout` upstream, in Parley.

## Decision

Chosen option: 1, because it takes three quarters of the bytes from every text that is a label and
leaves every other as it is.

§1. **A `Label` is what Parley answered.** `Shaping` holds `Form::Lines(Box<Layout<Unpainted>>)` or
`Form::Label(Label)`. A `Label` is copied from a layout Parley has built and broken, never made
from a guess at the text, and only where all of these hold (`Label::of`):

- one span, one line, one run, left to right in a left-to-right paragraph;
- each cluster is one glyph at its pen, whose id fits the display list's `u16`, and none moves the pen
  back, since the end of such a line is not the farthest its pen comes;
- the line has no hard break and no white space at its end, whose hang depends on the box;
- the text is at most 256 bytes long, so that the shape cache has room for its lines in any
  box but one a few letters wide;
- the text has no ellipsis overflow and is not justified: ADR-0503's cuts and Parley's gaps need the
  layout.

It holds the run's font, synthesis, requested weight, size, variation coordinates and metrics, the
line's metrics and how far the first glyph's face is off them, and for each cluster its glyph, its
advance and its length in bytes.

§2. **A kept line is read through one view.** `KeptLine` is a `Line` of Parley's or a `Label` and where
its box puts it, and gives a line's text range, origin, clusters and glyph runs. Painting, ink, carets,
hit tests, line metrics, backgrounds, decorations and the ellipsis of a cut paragraph read that and no
layout. What breaks lines (`LineEnds`, `StableWidths`, `Cutting`, `move_to_box`) asks the shaping for its
layout, and has one answer for a label: its line fits every box as wide as its advance, and any box where
the text does not wrap. Where an alignment places the line, `line_start` computes it from the box's
width and the line's, so another box moves a label without a breaking. What was placed and painted of it
goes with that move (`RewidthOutcome::Lines`), and its ink is not kept in the shaping, which stands for each box.

§3. **A label is made where the text stands, and once.** A painter's committed layout makes it
(`Purpose::Commit`), out of a shaping that nothing else holds; a measurement never does, so a text
measured before its layout is still shaped once for both, and neither does a block of a long text, which an
edit or a drag soon breaks. A text whose shaping other painters share by
its lines stays with them. A label answers for each box its line fits. For a narrower one, asked by a
layout or by a measurement of a text that is laid out, the text is shaped again into lines, and the painter keeps
what a measurement shaped so for the next question and the layout. `Shaping::has_broken` stands on those,
and on a text that has had more than one line, and no shaping with it becomes a `Label`. So a painter shapes
a text at most twice while its text, style and fonts stand, whatever boxes it is asked of, as long as the cache
holds what it lent, which only the bound on its bytes takes.

The shape cache is asked first. It answers with a label only where that fits the box under the same
alignment, line limit, wrapping and overflow. A paragraph under others is found from a kept layout that has
the lines, and where the text is kept as a label alone it is shaped again, as in a box that breaks it. Lines
shaped for a text the cache had as a label are kept at once and not the second time, so of all its painters
the first that needs them shapes it, and one label of the text goes from the cache for them where painters
hold it in all the boxes it is kept in. A painter back in a box the cache has a label for takes the label where the
cache has the lines too, and otherwise keeps its own.

§4. **A label that changes is a label again.** It has no buffers. Its next text is shaped in the ones the
context keeps, in the place of the old one, and takes three blocks from the heap, besides the text its span holds, where a copy of a layout
takes more than twelve. A changed text that is measured before its layout would copy a layout each time, so
from the first such measurement on it is shaped in buffers of its painter's own
(`Shaping::serves`) and stays in lines: the first such value asks for those buffers, and each later value of
a counter in a table's cell allocates what it did.

### Consequences

- Good, because a label of nine letters keeps 416 bytes in four blocks, besides the text its span holds, where it kept 1.6 kB in more
  than twelve, all its painter's layout holds counted.
- Good, because a kept text is counted for fewer bytes, so the shape cache's bound holds more pages.
- Good, because an aligned label moves with its box without a breaking.
- Bad, because the first box that breaks a label costs a shaping, where ADR-0491 counted. It comes
  once a painter, and a resize over a page of labels meets each at the width that label no longer fits.
- Bad, because the same text aligned, limited or cut otherwise than its kept label is shaped again, where
  a kept layout was broken anew. The lines it leaves answer every further painter of either kind.
- Neutral, because what copies a layout for the first width it counts does so later: the resize of 1000
  messages asks for 2% more blocks once it is measured, and 23% fewer bytes.
- Bad, because the alignment rule of one line exists here as well as in Parley: a test holds the
  two equal.
- Neutral, because text on several lines, in several faces, right to left, with marks, with a ligature
  or with an ellipsis holds what it held, and one block more: its layout is boxed.

### Confirmation

- `flui-painting`'s `a_label_answers_as_its_lines_do`: for a corpus of texts, styles, alignments and boxes, each
  paragraph kept either way answers alike, bit for bit: metrics, content widths, painting, ink, carets at
  every offset, hits over a grid, boxes, line metrics, decorations and backgrounds. The corpus
  has the texts §1 refuses too, with the form each is kept in.
- `a_label_holds_what_its_line_shows` counts the bytes and the blocks of one.
- `a_changed_label_is_shaped_in_the_contexts_buffers`: the blocks of each value of a counter.
- `a_label_is_shaped_again_once`: a layout, a measurement and both, each in narrower and wider boxes in turn,
  and four painters that share a text laid out in those boxes.
- `a_painter_keeps_the_lines_only_it_has`, `the_lines_of_a_label_are_kept_whoever_holds_it`: the shape cache
  with a label and without its lines.
- `a_text_asked_before_its_layout_is_shaped_once` stands as it is.
- `dashboard_startup_{300,1000,3000}` hold the bytes of a row, 28.7 kB with labels.

## Pros and cons of the options

### 1. A record of the one line beside Parley's layout

- Good, because it copies answers and makes none: shaping, fallback and breaking stay Parley's.
- Good, because the caret queries already read `PlacedLines`, built from a line's clusters whichever
  way they are held.
- Bad, because two forms exist, and each reader of a line goes through a view.

### 2. Drop the layout and shape again at the first query

- Good, because it holds the least.
- Bad, because a query would need the font context, and a hover over text would shape it; a
  collection that has gained a face since could answer with other glyphs than the ones on screen.

### 3. Tables of our own for every text

- Good, because one form is left, and paragraphs shrink as labels do.
- Bad, because a line's ends are shaped again where letters join, which needs Parley's `Reshaper`
  and its breaker: that is a fork of the layout crate.

### 4. A label that knows where its line may end

- Good, because a narrower box is counted, and only placing its lines shapes.
- Bad, because the sums hold only where no letters join across an end, which `LineEnds::read` learns
  from two breakings of a layout: each label would pay for them at its making, where few meet a narrower box.
- Open: the record has room for it, should a measured resize show the shaping of §3.

### 5. Change Parley

- Good, because each user gains.
- Bad, because its `Layout` serves an editor's text, whose tables are the ones it needs, and the
  change is another project's to time. Nothing here prevents it.

## More information

Revisit when a measured page holds most of its text on several lines, or in several faces: the
record then takes a list of runs.
