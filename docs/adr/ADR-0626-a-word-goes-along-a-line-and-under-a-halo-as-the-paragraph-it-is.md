# ADR-0626: A word goes along a line, and over a halo, as the paragraph it is

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (the paragraph that crosses the display list),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the two routes of a glyph),
  [ADR-0624](ADR-0624-a-map-of-shapes-is-cut-into-meshes-off-the-frame-and-painted-layer-by-layer-over-all-its-tiles.md)
  (the map whose streets have names)

## Context and problem statement

The name of a street on a map follows the street, and it lies on streets, parks and water at once, so
an edge in the colour of the ground, a halo, has to keep it legible. A chart with a label on its curve
and a caption over a photograph ask for the same two things. `flui-painting` shapes a paragraph with
upright glyphs only, and what a paragraph is drawn with is its fill.

A view of a city shows about a hundred such words, twenty letters each, and they stay while the map
is moved and zoomed under a finger. How does a letter get a direction of its own and a halo without a
second path for text through the display list and the engine?

## Decision drivers

- One shaper and one atlas: ligatures, marks, fallback faces, bold and variable fonts work along a line
  because they work in a line.
- A zoom rasterizes nothing new, and a word costs an instance a letter, a halo as much again.
- A letter with a halo has no hole in it and no seam where two halos meet.
- Text that does neither pays nothing.

## Considered options

1. Both are values of the shaped paragraph: a turn for each glyph, and a halo in the key of its glyphs.
2. A draw operation of its own for text along a line, with the line in it, and a stroke width on the
   draw, as Skia's text blobs with `RSXform` and stroked paint have them.
3. The halo as copies of the word around the word: eight draws a point apart.
4. A halo read out of the field the letter already has, with another threshold in the shader, as
   MapLibre does with its one-channel fields.
5. Letters as paths.

## Decision

Chosen option: 1, because each is a function from a paragraph to a paragraph, and what holds a
paragraph, compares it, records it, keeps the recording or bounds its ink holds these.

**§1 Along a line.** `ShapedParagraph::along(line, start, height)` answers the paragraph with its glyphs
on `line`, and the offset to draw it at. Each letter has its middle on the line and goes the way the
line does from where the letter begins to where it ends, so a kink smaller than a letter turns it a
little. A mark is placed with the letter its ink is over. The box of the result is what it inks within,
in the space of the line. A paragraph the line has no room for is refused by `None`: how much a line may
bend under a word, and which way round it is read, belongs to who places it. `ShapedRun::turns` tells the
turns, a `GlyphTurn` for each glyph, behind one word of the paragraph that is empty in all others.

**§2 The engine** draws such a paragraph by the field route alone, each glyph in a space turned about its
pen. A letter of it that happens to be upright takes the field too, or one word would be drawn two ways.
The quads of a run do not share a space then, and a gradient over the paragraph is drawn as the one
colour that stands for it.

**§3 A halo.** `ShapedParagraph::halo(width)` answers the paragraph whose glyphs reach `width` past their
outlines with round corners; it is drawn first, in the colour of the halo, and the paragraph over it.
`Synthesis::halo` in the glyph's key counts the width in 1/768 of an em in a byte, so it is a third of
an em at most, and sizes share glyphs. Mask and field are both made from the plain distance to the outline
plus the width: such a shape has no corners a median would have to keep, and no holes, where a stroke of
the outline winds against itself in a counter smaller than the halo. A halo has no stripes, and a colour
glyph has no halo. `ShapedParagraph::is_halo` tells one from a word to those who read what is written: the
contrast rule takes it for the ground the word lies on.

### Consequences

- Good, because the display list has no new operation, and the damage, the chunks and the kept recordings
  of text hold for words along a line as they are.
- Good, because any halo up to a third of an em is even: the field is as wide as it needs, where a
  threshold in a shared field stops with the field, a twenty-fourth of an em past the outline here.
- Bad, because a halo is a second image of each letter in the atlas, about twice the size of the
  letter's. The letters of a map are the same few.
- Bad, because the halos of neighbouring letters are blended one over the other: a halo one sees through
  is darker between the letters. A `save_layer` makes it one.
- Bad, because a word along a line is a new paragraph for each line, made at the cost of a copy.
- Neutral, because backgrounds, underlines and shadows of spans do not follow a line: they are not of the
  shaped paragraph.

### Confirmation

- `crates/flui-painting/tests/along_a_line.rs`: the way of each letter at a corner, a mark on its letter, a
  level line, a line too short, the room a halo asks for.
- `a_halo_holds_its_glyph_and_no_hole` (`crates/flui-painting/tests/glyph_mask.rs`), and that a colour glyph has none.
- `a_word_is_judged_against_its_halo` (`crates/flui-rendering/tests/text_contrast.rs`).
- `a_word_along_a_straight_line_is_the_word_turned` and `a_halo_goes_round_its_word`
  (`crates/flui-engine/src/tests/letters_along_readback.rs`) hold the pixels on both routes.
- The random scenes of `flui-engine` draw a word along a bend over its halo.

## Pros and cons of the options

### 2. A draw operation of its own

- Good, because the line could change without a new paragraph.
- Bad, because each reader of the display list (bounds, damage, fingerprints, folding, the headless
  renderers, the driver's reading of text) learns a second kind of text.

### 3. Copies around the word

- Good, because nothing changes below the painter.
- Bad, because it is eight draws a word where a halo is one, its corners are a square's, and the
  edges of the copies add up unevenly on small text.

### 4. Another threshold in the letter's field

- Good, because no second image is kept.
- Bad, because the field of FLUI's letters ends 2 texels past the outline at 48 an em, half a point on a
  word of 12; wider fields for all letters cost the atlas more than halos of a few do.
- Bad, because the median of three channels has false edges away from the outline, and a mask at rest has
  no distance to read.

### 5. Letters as paths

- Good, because any width and any join is a stroke.
- Bad, because a view has two thousand letters, each cut again when the scale changes.
