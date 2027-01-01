# ADR-0509: A text is filled with a colour or a gradient, and the glyph pipeline draws both

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-23
- **Revised:** 2026-12-24: a gradient's colours are a `ColorRamp`, which has no stops a text refuses; 2026-12-29: §5, the
  letters of ordinary text are a kind of run of their own;
  2027-01-01: Confirmation names `crates/flui-painting/tests/text_fill.rs` directly
- **Supersedes:** [ADR-0309](ADR-0309-every-text-paint-attribute-crosses-the-display-list.md) §1's clause that a
  `TextStyle` paints its glyphs with `color`,
  [ADR-0310](ADR-0310-a-text-decoration-is-drawn-where-its-font-puts-it.md) §1's and §3's clause that a decoration without a
  colour of its own takes the colour of the glyphs (it takes their fill), and
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §4's
  clause that a run carries a colour and no other paint attribute
- **Related:** [ADR-0066](ADR-0066-display-list-command-representation.md) (the closed `DrawOp` vocabulary),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the two routes a glyph is drawn by), [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  §4 (a gradient dithers), [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  §1 (coverage is corrected for the colour under it), [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  §2 (a kept recording is spliced moved by whole pixels)
- **Sources:** Compose's `TextForegroundStyle` holds a colour or a brush and draws the brush over the whole text,
  since "Android paint applies a given shader only to the entire text, not the specific span region"
  ([Kotlin Slack, 2025](https://slack-chats.kotlinlang.org/t/29604575/)); CSS paints a background and clips it to
  the text of its element ([`background-clip`](https://developer.mozilla.org/en-US/docs/Web/CSS/background-clip));
  SwiftUI gives a range inside a `Text` a gradient of its own
  ([`foregroundStyle` inside `Text`](https://nilcoalescing.com/blog/ForegroundStyleInsideTextInSwiftUI));
  `vello` 0.9.0 `src/scene.rs:2005` (`DrawGlyphs` takes a brush and a `brush_transform`); Flutter's
  `TextStyle.foreground` is a `Paint` whose shader is placed in the canvas's coordinates
  ([`TextStyle.foreground`](https://api.flutter.dev/flutter/painting/TextStyle/foreground.html))

## Context and problem statement

A box, a rounded box, a circle and a path are painted with a `Shader`; a text is painted with a `Color` and
nothing else.

| Fact | Evidence |
|---|---|
| `TextStyle::color` is the only paint of the glyphs | `crates/flui-painting/src/typography/text_style.rs:212` |
| A run of a paragraph carries `Option<Color>`, the command one `Color` | `crates/flui-painting/src/display_list/paragraph.rs` (`RunData`), `DrawOp::Paragraph` |
| A glyph instance carries four colour channels and the glyph shader reads no gradient | `crates/flui-engine/src/record/instancing.rs` (`GlyphInstance`), `crates/flui-engine/src/shaders/glyph_instanced.wgsl` |
| `RenderShaderMask` could tint a text drawn into a layer of its own, and no widget makes one | `crates/flui-objects/src/proxy/shader_mask.rs:50` |

A heading whose colour runs from one brand colour to another, a price that shines, a loading text with a moving
highlight: each needs a mask layer an application cannot ask for. How does a style say that a text is filled with
a gradient, which box is the gradient laid over, and what does it cost to draw?

## Decision drivers

- **A plain text costs what it did:** the same instance, the same pipeline, the same counts per frame.
- **No layer for a gradient text.** Its glyphs are drawn once, into the pass they stand in.
- **The gradient follows the text,** where it is scrolled, wrapped or centred, and an application gives it no box.
- **One fill.** An attribute has one field, so a child's colour is never hidden by its parent's gradient.
- **Paint stays paint:** a new gradient shapes and lays out nothing.

## Considered options

How a style says it:

1. The field `color` becomes `fill: Option<TextFill>`, a colour or a gradient.
2. A second field, `gradient`, beside `color`.
3. A wrapping widget over `RenderShaderMask`.

Which box a gradient is laid over:

4. The box of the text the style was set for.
5. The whole paragraph, as Compose does.
6. The canvas, as Flutter's `foreground` does.

How the engine draws it:

7. Glyph quads that name a gradient where they carry a colour, and a pipeline that looks it up.
8. The coverage of the glyphs as a layer that masks a gradient box.
9. A colour per corner of each glyph's quad.
10. The outlines as a path under the gradient pipelines.

## Decision

Chosen options: 1, 4 and 7. One field keeps inheritance as it is; the box of the styled text is the one a reader
sees; and a glyph that looks its colour up is as cheap as one that carries it, but for the lookup.

### §1 A style has a fill

```rust
/// What the glyphs of a text are painted with.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum TextFill {
    Color(Color),
    /// Laid over the box of the text it was set for.
    Gradient(Arc<Gradient>),
}

impl From<Color> for TextFill;
impl From<Gradient> for TextFill;

Text::new("Aurora").style(TextStyle::new().with_gradient(LinearGradient::horizontal(colors)))
```

A style's `fill`, set by `with_fill`, takes the place of `color`. Unset, it inherits, and a span's own fill replaces
its parent's whole, a gradient under a colour and a colour under a gradient alike. `with_color` stays and
`with_gradient` joins it. The gradient is `styling::Gradient`, the one a `BoxDecoration` takes, its places given as
alignments, so one value fills a button and its label.

A reader that has room for one colour asks `TextFill::flat()`: the colour of a flat fill, and of a gradient the
stop with the most opacity, the first of equals. A highlight that runs from clear to white to clear is white there
and not invisible, as its first stop would make it.

Two fills are interpolated as fills: two colours as colours, two gradients as `Gradient::lerp` does, and a colour
and a gradient as that gradient with every stop in the colour. So a heading fades into its gradient without a step
where the gradient covers its box; one that ends inside it under `Decal` begins there as a colour over the part it
covers. Two gradients that `Gradient::lerp` refuses, of different kinds or of geometry it cannot interpolate, change
over at the half.

### §2 The box is that of the text it was set for

A span that sets a gradient sets it for itself and its descendants. The gradient is laid over the box around all
of that text as it is laid out: from the left of its leftmost line to the right of its rightmost, and as tall as its
lines. Those of a paragraph's root are all the lines it shows, blank ones too; those of a span run from the first
line that shows some of its text to the last. White space a line ends with is outside the box, so a
span that begins with the space its line breaks at begins on the next one; a line `max_lines` drops is outside, and
so is text an ellipsis stands for, which is itself inside the box of the paragraph's root, whose fill it takes. Text
of white space alone has no box and no ink.

- A gradient of the root (a `Text`'s own style, or one from a `DefaultTextStyle`) runs over the text's own lines,
  not over the width the paragraph was given: the last colour is reached at the last letter, centred or not.
- A child with a colour of its own keeps its place in the box, so the gradient goes on after it as if it were not
  there. Two words that each set a gradient have a box each, though the gradients are equal: whose text it is
  comes from the span tree, never from comparing gradients.
- A long text (`LongTextPainter`) paints the blocks in view, each from the gradient of the whole text: its height
  is the sum of its blocks', and none is an estimate
  ([ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md) §3). How far
  each block's lines reach sideways is kept with them, so a paint walks no line out of view.

Ink may leave the box: a swash, a slanted last letter, a mark over the first line. It takes the colour of the
nearest place in the box, whatever the gradient's tile mode, which says how the gradient goes on inside the box. A
`Decal` would cut such a stroke and a `Repeat` would tip it with the colour of the far end.

A gradient is placed where its box is known, by `PlacedGradient::try_new`, and one that cannot be drawn there is
refused there: its geometry is not finite in the box or its sweep has no span an `f32` holds (`valid_bounds`, the
check a decoration's gradient passes), or it has more
stops than a draw may (4096). The text paints in its `flat()` colour then. So the engine is given no gradient it
refuses, and a fill is never a recording error (ADR-0309 §4).

### §3 What takes the fill

The glyphs do, and a decoration without a colour of its own, laid over the same box. No line runs under the white
space a text ends with, so none leaves the box sideways; one thicker than its line goes on above or below it as the
gradient's tile mode says. A colour glyph keeps its
colours and its own opacity: the gradient's alpha is not its own. One whose paint reads the text's foreground reads
`flat()`, since its image is kept per colour. A shadow keeps its own colour and `background_color` stays a colour.

The contrast audit answers `ContrastUnknown::GradientFill` for a run with a gradient, as it answers
`UnresolvedBackdrop` for a text over one: the lowest contrast may lie between two stops that both pass (black to
white over a middle grey).

### §4 On the display list

The fill of the root rides on the command, as its colour did, and a run says only a fill of its own:

```rust
/// What a paragraph, or a run of it, is painted with.
#[derive(Clone, Debug, PartialEq)]
pub enum GlyphFill {
    Color(Color),
    Gradient(Arc<PlacedGradient>),
}

DrawOp::Paragraph { paragraph: Arc<ShapedParagraph>, offset: Offset<f64>, fill: GlyphFill }

impl ShapedRun<'_> {
    /// `None` takes the command's.
    pub fn fill(&self) -> Option<&GlyphFill>;
}
```

`PlacedGradient` is the gradient's `Shader` in the paragraph's coordinates and the box it was laid over, valid by
construction. `Canvas::draw_paragraph` takes an `impl Into<GlyphFill>`, so a colour is given as it was.

No fill is in a shaping or a layout (ADR-0065). What the painter keeps beside a layout is what each shaped span is
painted with, where that is not the paragraph's fill: the place of its fill in a list of those the text shows, a colour
once for the spans near one another that have it, a gradient with the bytes it was set for. That tells two trees apart: a
parent's gradient over two words is one, and the same gradient set on each of them is two, so over one shaping neither
takes the painting the shape cache kept for the other. A painting holds the same list, its gradients laid over the
lines, and a run names its fill by the same place, so a run's record is 36 bytes. A run ends where the fill changes.

- A gradient of the root that moves (a highlight that runs over a loading text) changes the command alone: each
  frame places the gradient and draws the glyphs it had, which are the same `Arc`.
- A gradient of a span that moves has the paragraph's glyphs collected again from the same layout, as a span's
  colour does.
- The blocks of a long text hold no fill. Its box moves with an edit that adds a line, and what was collected of
  each block stands.

### §5 In the engine

- A quad of a gradient run is a `PlacedGlyphInstance`, 80 bytes, in the list of the glyphs that are mapped or read off
  a distance field, so that capture, splice,
  cull, ink and run order carry it as they do a glyph. A bit of its page lane says that its colour lanes hold the
  place of the quad's corner in the box, the index of a header, and an alpha. The alpha stays in the lane a colour
  has it in, so an opacity group that is folded into its instances folds into these. Both routes of ADR-0430 record
  it.
- The header stands among the segment's gradient stops, as long as two of them: the scale from the quad to the box,
  the size of the box, the kind, the tile mode, the space and alpha of its ramp, the number of stops and how far before it they start,
  and the kind's geometry as the box gradients pack it. It names its stops by distance, so where a segment's stops
  move in the frame's texture the index of the header moves and nothing else, as `stop_offset` does. A run
  takes the header one of the last 8 held by its paragraph has for its gradient and its size. Where there is none it
  adds one, after the stops of the gradient where the segment holds them for another size and after its own where it
  does not. A segment without room for them is sealed before that run.
- The vertex stage reads the header once per corner and hands on the place in the box. The fragment stage moves the
  place into the box (§2), takes the coverage as `glyph_placed.wgsl` does and the colour as `gradients/*.wgsl` do,
  corrects the coverage for that colour, and dithers. What both need of a gradient (the tile modes, the parameter
  of each kind) is in `gradients/parameter.wgsl`, and what both need of a glyph page in `include/glyph_page.wgsl`.
- The pipeline has the three bind groups of the plain glyph's. The second, the atlas, has the stops texture beside
  its two pages: a layout of its own, read by the vertex stage too, since a fourth group is all WebGL2 has and the
  source filters use it. The group is kept beside the stops texture it reads and is dropped with the atlas's pages.
- A paragraph with a gradient in it is drawn whole through that pipeline, its plain runs too: the bit tells the two
  readings of the colour lanes apart, and one text is one draw, or one in each segment where it was sealed between
  its runs.
- A recording spliced moved by whole pixels moves its quads. Their places in the box are their own, so neither they
  nor the header change.
- Gradient glyphs are drawn through a pipeline that is built with the deferred ones or by the first frame that draws
  one. In the order of the runs a gradient's glyphs and placed ones are one kind, and where nothing between them holds
  them apart their runs join, through the gradient's pipeline. The letters of ordinary text are another kind
  (`GlyphInstance`, 28 bytes: whole device pixels, one colour of 16 bits a channel): a list with prices in
  gradients among its labels is two draws and its labels stay short, where one kind for both would have every letter
  of the segment take 80 bytes.

### Consequences

- Good, because a gradient text costs its glyphs, whatever their number of lines, and no pass, texture or blend
  group.
- Good, because each word of a line can have its own gradient, which Compose cannot draw and Flutter needs a
  measured offset for.
- Good, because a text under a rotation, a zoom, a clip or an opacity is filled right by the machinery it has.
- Good, because a moving highlight over a whole text collects no glyph.
- Bad, because `TextStyle::color` goes: a reader asks `TextStyle::fill` and `TextFill::flat`, and a
  serialized style that names `color` is read without a fill.
- Bad, because a segment with a gradient text is drawn in painter's order without the early depth pass, as one with
  a radial gradient is (ADR-0427 §3).
- Neutral, because a text with an outline is not decided here: the distance field of ADR-0430 holds four texels
  of a 48-pixel em, which bounds a stroke it could draw to about a twelfth of the font's size.
- Neutral, because a fill is a word longer than a colour in every style: a `TextStyle` is 80 bytes with it, which
  the compiler holds, since the properties few styles set are behind one shared pointer. The dashboard of 3 000
  orders keeps 32 000 styles. A painted paragraph is no larger for it.

### Confirmation

- The compiler: `TextStyle::layout_affecting_eq` and the style's merge name every field, `GlyphFill` takes the
  place of the colour each reader asked for, a run kind is matched without a wildcard, and
  the sizes of `GlyphInstance`, `TextStyle` and `ShapedParagraph` are asserted.
- `crates/flui-painting/tests/text_fill.rs`: `a_gradient_is_laid_over_the_text_it_was_set_for` (one
  line, wrapped, centred, at the far edge, right to left, justified, wider than its box, white space at an end, white
  space alone, dropped lines, an ellipsis, a coloured child in the middle, a span over two lines, one whose line breaks
  at its first space, two words with equal gradients beside a parent with the same one, a word in a gradient of its own
  at the start of a span with another),
  `a_new_gradient_shapes_and_lays_out_nothing` (a gradient of the root draws the very glyphs),
  `two_trees_over_one_shaping_keep_their_gradients`, `each_word_has_the_fill_of_its_own` (colours that come back near
  and far down the text, one a span has of its parent, equal gradients side by side),
  `a_fill_no_text_shows_changes_nothing`, `a_decoration_takes_the_gradient_of_its_glyphs`,
  `fills_are_interpolated`, `a_gradient_that_cannot_be_drawn_paints_its_flat_colour` (table: no finite geometry, 4097
  stops, sweeps without a span, a radius that is no number,
  a clear first stop), `a_long_text_is_one_box` (an edit that adds a line, a new width and a new alignment included),
  `a_long_text_is_filled_from_its_top_however_far_down`.
- `flui-rendering`: two rows of `a_text_is_judged_only_against_a_colour_the_scene_proves_is_behind_it`, the contrast
  audit's table.
- `flui-engine`, the rows of `gradient_text_reads_back`: `each_place_shows_the_gradient_under_it` (linear in each tile
  mode, radial and sweep, on both routes, against the gradient drawn as a box),
  `ink_past_the_box_takes_its_nearest_colour` (each tile mode), `a_gradient_text_fades_with_its_group` (in no pass of
  its own), `a_colour_glyph_keeps_its_colours`, `a_glyph_that_reads_the_texts_colour_reads_one`,
  `a_gradient_text_adds_no_pass_and_no_draw`, `prices_in_gradients_cost_a_list_one_draw`,
  `texts_in_two_segments_read_the_stops_of_their_own`. Beside them,
  `a_paragraph_goes_on_in_the_next_segment_where_its_stops_find_no_room`,
  `the_group_over_the_glyph_pages_goes_when_they_do` and `a_gradient_of_one_colour_is_corrected_as_the_colour_is`.
  A spliced and a moved recording are rows of `a_recording_spliced_after_another_prefix_equals_one_recorded_there` and
  `a_chunk_moved_by_whole_pixels_hits_the_recording_cache`, and the run kind is one of `sample_pass_readback`'s.
- `perf_a_moving_gradient_repaints_its_heading_alone` holds what a heading with a moving gradient over a list costs a
  frame; the other scenarios keep their counts, since none draws a gradient text.

## Pros and cons of the options

### 1. One field, `fill` (chosen)

- Good, because the merge rule of a style, a set field wins, is right as it stands.
- Good, because a third fill (an image, a shader program) is a variant.
- Bad, because the field changes its name and type under every literal.

### 2. A `gradient` field beside `color`

- Good, because nothing written changes.
- Bad, because a child's `color` under a parent's `gradient` needs a rule neither field states, and each reader of
  `color` reads a colour that is not painted: ADR-0309 removed `foreground` for this.

### 3. A widget over `RenderShaderMask`

- Good, because it serves any subtree, and may still be added.
- Bad, because it draws the text into a layer, masks the text's shadows and emoji too, and cannot fill one word.

### 4. The box of the styled text (chosen)

- Good, because it is what CSS does for the element whose background is clipped, with the text's lines for the box.
- Bad, because the span tree has to be read for it, not only the merged style of each span.

### 5. The paragraph

- Good, because one box serves every run.
- Bad, because a word shows the few colours that happen to pass under it.

### 6. The canvas

- Good, because nothing is computed.
- Bad, because the application must know where the text lands, and a scrolled text slides under its gradient.

### 7. Glyphs that read a header (chosen)

- Good, because the cost is a texture read per corner and the lookup a gradient box does per pixel.
- Good, because it is exact at every pixel for every kind, as Vello's brushes under a glyph run are, without a
  compute pipeline.
- Bad, because the colour lanes of a glyph have a second reading, which one bit tells apart.

### 8. A mask layer

- Good, because every part exists.
- Bad, because of two passes and a texture as large as the text for each, and a kept recording that holds a layer.

### 9. A colour per corner

- Good, because a two-colour linear gradient needs nothing else and is exact.
- Bad, because a stop inside a glyph, a radial or a sweep gradient is wrong, most in the large headings gradients
  are used for.

### 10. Outlines as a path

- Good, because a stroke comes with it.
- Bad, because small text loses its hinting and its atlas, and each glyph is tessellated.

## More information

Revisit §3's flat foreground when a font's colour glyphs are drawn from their layers instead of an image, and the
Consequences' outline when a stroked text is asked for.
