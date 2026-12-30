# ADR-0492: A long text is laid out in blocks, and an edit lays out the blocks it touches

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §1's clause "A multi-paragraph buffer is never one `Layout`" only: a `TextPainter` always laid out
  its text, line breaks included, in one. It also builds option 4 of
  [ADR-0485](ADR-0485-a-field-of-many-lines-is-the-one-field-given-its-lines-as-a-value-and-scrolls-inside-its-own-layout.md)
  without that option's estimates.
- **Superseded-by:** [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md) §4,
  for the consequence that a field does not need the placeholders a `TextPainter` keeps only:
  `LongTextPainter` takes the boxes of its text, block by block.
- **Related:** [ADR-0065](ADR-0065-painting-owns-shaping-text-crosses-the-display-list-shaped.md) (a recolour shapes nothing),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) (one layout measures and paints),
  [ADR-0204](ADR-0204-synthetic-semantics-nodes.md) (the runs a field publishes)
- **Revised:** 2026-12-30: the consequences say what a reader is told of an edit. 2026-12-24: the consequences count blocks whose buffers fit them. 2026-12-23: §2 says how a
  block's lines follow a new width (ADR-0491)

## Context and problem statement

`RenderEditable` laid a field of many lines out as one Parley paragraph. One key shaped the whole text,
broke it, collected every glyph for the display list and compared them all with the last frame's:

| Lines of 16 bytes | A key, its frame included | A caret move |
|---|---|---|
| 100 | 0.81 ms | 0.06 ms |
| 1 000 | 5.8 ms | 0.23 ms |
| 10 000 | 58 ms | 1.9 ms |

(Headless, no semantics, release, four cores of a 2.3 GHz Xeon, means of twenty.) The layout of 10 000
lines holds 12.3 MB, and its glyphs to paint 2.4 MB. A log, a source file or a long note misses every
frame. Which part of a long text does a key lay out, and what do the other parts keep?

## Decision drivers

- A key in 10 000 lines does what it does in 100: the same shaping, the same painting, the same number
  of allocations.
- The scroll bar, a jump to the end and a caret are right the first time. A height that is an estimate
  until someone scrolls past it moves the text under the reader.
- Every query answers for any place in the text (an input method asks for a rect off screen, a
  selection ends there), outside a layout pass and so without a text context to shape with.
- Opening a text and holding it cost about what they cost before.
- One paragraph layout: carets, bidi, hit testing, decorations and paint stay `ParagraphLayout`'s.

## Considered options

1. Blocks: a few paragraphs share one Parley layout, every block is laid out, and positions are sums.
2. A layout for each paragraph, all kept.
3. Layouts near the viewport, and estimated heights for the rest.
4. `TextPainter` cuts every text into blocks itself.
5. The whole text in one layout, reflowed in part inside Parley.

## Decision

Chosen option: 1.

```rust
/// One text of one style: what a field of many lines holds.
pub struct LongTextPainter { /* text, style, settings, blocks */ }

impl LongTextPainter {
    pub fn new(text: impl Into<String>, style: TextStyle, direction: TextDirection) -> Self;
    pub fn set_text(&mut self, text: &str) -> Invalidation;
    pub fn layout(&mut self, m: &mut TextMeasurement<'_>, min: f64, max: f64) -> Result<(), TextMeasurementError>;
    pub fn paint(&self, canvas: &mut Canvas, offset: Offset<f64>, shown: Range<f64>, ranges: &[(Range<usize>, TextDecoration)]);
    // and TextPainter's caret, hit-test, line, selection and word queries
}
```

A field of one line keeps its `TextPainter`; `RenderEditable` holds one or the other (`FieldText`) and
no longer lends the painter out.

### §1. A block is a few whole paragraphs in one layout

The text is cut after LF, CR, CR LF and U+2029, the breaks that both end a line in Parley and separate
paragraphs in the bidirectional algorithm. A block takes paragraphs while it holds at most 16 of them
and 512 bytes, and one paragraph whatever its length. The empty line that its last break opens is left
out of every block but the last: it is the next block's first.

U+2028, VT, FF and U+0085 are no cuts. The first ends a line and no paragraph, so bidi levels go on
over it; Parley 0.14 ends no line at the others.

What a line looks like depends on nothing past a cut, with one exception. A character that belongs to
no script (a digit, a space, a mark) takes its script from the text before it, across a break too, and
a font with features for one script may shape it by them. In a block it takes the script of its own
block. The two differ only where a paragraph starts with such characters after a paragraph of another
script, and in glyph features there.

### §2. An edit lays out the blocks it touches

`set_text` finds the one stretch in which the texts differ (`flui_foundation::TextEdit`), cuts the
blocks it touches again and joins them with a neighbour that one block can hold too, so edits leave no
trail of small blocks: no two neighbours fit in one, so there are fewer than twice as many as a fresh
cut makes. The next `layout` lays out the blocks without a layout and leaves the others theirs, with
what they draw besides glyphs. A block's glyphs are kept with its distance below the place they are
drawn from (§5): a scroll keeps them, and an edit above that moves the block down has them collected
again when it is next painted.

The fonts, a style that shapes, the sizing, the weight, the direction and the alignment are one for
all blocks, and a change of one lays every block out. A block is shaped with no colour, so a recolour
lays out none and rebuilds no glyphs. At a new width a block's lines are added up from its shaping and
placed when the block is painted or asked, as one paragraph's are
([ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)),
and Parley breaks those that sums do not tell.

A layout goes through the text context's buffers and not its shape cache, where 625 blocks would push
out what labels share.

### §3. Every position is exact

Each block holds its first byte, its first line and its top, the sum of the heights above it in `f64`;
a layout adds them up, and a query finds its block by bisection. No height is an estimate, so nothing
corrects a scroll offset but an edit.

The box that aligns the lines is as wide as the widest line of any block. A layout guesses it from the
lines measured last, and where the widest is new or gone, and only for lines that a box places
(centred, right-aligned, justified, right-to-left), a second pass moves them.

Dry sizes, baselines and intrinsic widths read the layouts that stand and lay out the rest for the
question.

### §4. A layout is whole or it is not read

The painter holds no layout, one of some blocks (after an edit) or one of all; only the last paints and
answers where something is. A word is read from the text and needs none. `set_text` takes that state
for the time it cuts blocks again and `layout` for the time it runs, so an error or a panic part way
leaves no layout, and the next one lays every block out.

### §5. A field paints the blocks in view

`paint` takes the part of the text that is shown and records the blocks that reach into it, or that ink
reaches it from: glyphs within four times the font's size, a decoration by its thickness, a shadow by
its offset and blur. Marks piled higher than that over a letter are cut with the block that holds them.
A field as tall as its text is shown whole and records it whole.

The blocks are drawn as one paragraph is: every background, then each shadow in list order over all
blocks, the lines under the glyphs, the glyphs and the lines over them. The glyphs of neighbouring
blocks, and the shadows they cast, are drawn from one place, with the blocks' tops in their baselines.
A raster rounds a paragraph's place and its baselines apart, so a place for each block would set the two
lines at a cut a pixel too near or too far at a scale such as 1.1, and a shadow a pixel off its glyphs.
The place is the last multiple of 65 536 pixels above the first block in view, which for the first of
them is the start of the text, and a view that goes on for twice that length takes a second one there. So
the baselines stay exact to a 128th of a pixel in `f32`, and in the first 65 536 pixels every line lands
on the row it lands on in one paragraph.

A blurred shadow is blurred block by block. Where the blurs of two blocks overlap at a cut they are laid
over each other and not added, so the shadow is a few levels of 255 lighter there than in one paragraph.

### §6. The text stays one string

The controller, the view, the text store and the comparison that decides whether `on_changed` is called
share one text (`EditingSnapshot`), and an edit copies it once for them; the painter edits its own in place,
and the semantics tree takes a copy of the value. While an input method composes, the committed text
differs from the one shown and is built before and after each step. The passes that remain (these
copies, a comparison, the UTF-16 offsets a platform asks for) run over bytes at memory speed. No
structure of shared pieces replaces the string: every reader of a field's text, the application's
`on_changed` among them, takes a `&str`.

### Consequences

- Good, because a key costs what the screen does, whatever the text: 0.36 ms in 10 000 lines and
  0.36 ms in 100, a caret move 0.08 ms and 0.05 ms, measured as above. The Android and Web hosts read
  the whole text once more for either
  ([gaps](../gaps.md#a-field-of-many-lines-describes-its-whole-text-on-every-edit)).
- Good, because the blocks are exact: no scroll bar that jumps and no second pass after a scroll.
- Good, because tops are sums in `f64`. One layout adds its lines up in `f32`, whose step is 0.016 px
  at the end of 10 000 lines.
- Neutral, because opening a text still lays out all of it: 10 000 lines take 34 ms in place of 32, and at
  the peak 8.9 MB in place of 20.3, since each block is built in the one layout the context keeps for that
  and holds a copy whose buffers fit it.
- Bad, because a paragraph of a megabyte without a break is one block, and a key in it costs all of it.
- Bad, because there are two painters of text. `TextPainter` keeps what a field does not need (spans of
  several styles, a line limit, an ellipsis, placeholders) and `LongTextPainter` what a label does not.
  They share the layout, the resolution of styles and the painting of decorations.
- Good, because the semantics of a field stop at a block too: a key describes and compares the block it
  falls in, 0.6 ms in 1 000 lines and 2.9 ms in 10 000 where every line said again took 2.7 and 27. What
  still grows is the field's list of its runs, and a line added moves those after it
  ([gaps](../gaps.md#a-field-of-many-lines-describes-its-whole-text-on-every-edit)).

### Confirmation

- `a_long_text_answers_as_one_paragraph_does`: over generated texts of mixed scripts and every break,
  each query of `LongTextPainter` answers what `TextPainter` answers over the same text but for the
  rounding of the `f32` sums and the characters of §1 that begin a paragraph and have no script.
- `an_edited_text_is_the_text_laid_out_afresh`: after each of a chain of generated edits, the painter
  answers as one that never saw another text.
- `an_edit_shapes_only_the_blocks_it_touches` and `typing_on_and_on_stays_in_a_block_or_two`: the text
  context's count of shapings over the kinds of edit.
- `blocks_are_painted_as_one_paragraph` and `a_viewport_paints_the_blocks_it_shows`: the display list's
  glyphs, backgrounds, shadows and lines, their order and their places.
- `an_edit_at_an_end_or_a_cut_is_laid_out_afresh`: texts that empty and fill again, a block that becomes
  the last, a break split by a cut.
- `lines_far_down_keep_their_distances_at_any_scale` and `ink_that_reaches_into_view_is_painted` (§5).
- `a_refused_layout_leaves_none_to_read` (§4) and `a_dry_measurement_is_what_a_layout_gives` (§3).
- `perf_scaling_a_key_in_a_long_field_costs_what_it_does_in_a_short_one`: equal work counters and equal
  allocation counts over 100 and 10 000 lines with `on_changed` installed, and bytes that grow by the
  copies of §6 alone.

## Pros and cons of the options

### 1. Blocks of paragraphs

Android's `DynamicLayout` cuts its text into blocks of at least 400 characters "aligned on the ends of
paragraphs" and records each block's lines apart
([source, API 25](https://chromium.googlesource.com/android_tools/+/HEAD/sdk/sources/android-25/android/text/DynamicLayout.java),
`createBlocks`), over one packed list of lines that an edit splices.

- Good, because the fixed cost of a Parley layout (about 3 kB, 4 µs) is paid once per 16 lines.
- Good, because the list of blocks is short (625 for 10 000 lines, 62 500 for a million), so a plain
  vector whose positions a layout adds up again serves, and no balanced tree is needed.
- Bad, because a key shapes up to 512 bytes where one line would do: about 0.1 ms.

### 2. A layout for each paragraph

egui caches a galley per paragraph and joins them for each frame
([emilk/egui#5411](https://github.com/emilk/egui/pull/5411)); cosmic-text 0.19 keeps a `BufferLine` per
line ([buffer.rs](https://raw.githubusercontent.com/pop-os/cosmic-text/main/src/buffer.rs)).

- Good, because a key shapes the line it is in and nothing else.
- Bad, because 10 000 lines take 42.9 MB in place of 13.9, each block in the buffers Parley built it in, and
  68 ms in place of 34 to open, measured with
  one paragraph to a block.
- Bad, because the index has one entry a line, which asks for a tree at a million.

### 3. Estimates outside the viewport

CodeMirror 6 estimates the height of lines it has not drawn
([heightmap.ts](https://raw.githubusercontent.com/codemirror/view/main/src/heightmap.ts)); TextKit 2 lays
out what its viewport shows.

- Good, because opening a text costs a screen of it, whatever its length.
- Bad, because the estimates are corrected in view. CodeMirror's
  [changelog](https://cdn.jsdelivr.net/npm/@codemirror/view@6.43.0/CHANGELOG.md) records wild jumps
  (6.15.0), jumps when scrolling up through wrapped lines (6.14.1), a viewport that did not converge
  (6.9.0) and scrolls to the wrong place (6.2.4, 6.36.4); TextKit 2's scroller changes size and a jump
  to the end lands short
  ([Krzyżanowski, 2025](https://blog.krzyzanowskim.com/2025/08/14/textkit-2-the-promised-land/)).
- Bad, because a query off screen has no layout to answer from.

Blocks do not rule it out: a block could keep its height and give up its glyphs.

### 4. `TextPainter` cuts every text

- Good, because a long `Text` would profit too, and one painter remains.
- Bad, because a line limit and its ellipsis, placeholders, the silhouettes shadows are cast from and
  the one painted paragraph that labels share through the shape cache all assume one layout, for texts
  that nobody types into. A `Text` that shows a log can use `LongTextPainter` on its own merit.

### 5. A partial reflow inside Parley

- Good, because it would serve every user of Parley.
- Bad, because Parley 0.14 has none: its own `PlainEditor` rebuilds the whole buffer
  ([editor.rs](https://raw.githubusercontent.com/linebender/parley/main/parley/src/editing/editor.rs)),
  and its layout is one set of arrays indexed from the start of the text, so an edit near the top
  moves all of it.

## More information

A balanced tree of sums over shared pieces of text (Zed's
[SumTree](https://zed.dev/blog/zed-decoded-rope-sumtree)) makes an edit and a query logarithmic and a
copy of the text free. Over blocks its gain at 10 000 lines is some tens of microseconds, and the text
would no longer be a `&str`. It is the next step if a field has to hold a text of a hundred megabytes.
