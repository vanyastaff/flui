# ADR-0620: A letter of thin strokes has a distance field as fine as its outline takes

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  §1 only for the size of a field, which it gives 48 texels an em whatever the glyph
- **Related:** [ADR-0413](ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) §3 (how a field is made),
  [ADR-0528](ADR-0528-text-takes-the-stripes-of-its-display-where-its-place-is-opaque.md) (the bits of an instance
  this record shares with stripes)
- **Sources:** `google/skia@5db0949ba318d248ebc3d33c73ad1251bf95c243` `src/text/gpu/SubRunControl.cpp:28-39,85-121`
  (three sizes of a field by the size on the screen); `Chlumsky/msdf-atlas-gen@9f72ba0a56a574bb968b2ffdaf0653731418a22d`
  `README.md:143-144` (one size for a font, named by its author)

## Context and problem statement

A glyph drawn above 64 pixels an em, turned or zoomed comes from a distance field of 48 texels an em (ADR-0430). A
field is exact at its texels and mixed between them. Where a stroke, or the gap beside one, is about a texel wide, the
texels on its two sides are both past the middle and the mix cuts it off. A stroke of Inter Thin is a texel wide: half
of its glyphs strayed 0.26 of a texel or more from their outline, 2.6 pixels at 480 pixels an em, where Roboto
strays 0.04. How does a hairline letter keep its outline, and what does every other letter pay for it?

## Decision drivers

- A letter of any face lies within half a pixel of its outline at 480 pixels an em, but for short pieces where
  contours meet.
- A zoom asks the atlas for nothing after its second frame (ADR-0430): one key a glyph, whatever the scale.
- A letter that was right costs no byte more, and none is missing for the finer field of another.
- No pipeline more, no byte of an instance more.

## Considered options

1. The field is read back along the outline it was made from, and made finer where it does not hold it.
2. A larger size for every field.
3. A larger size for a face of a light weight.
4. Several sizes, chosen by the size on the screen, as Skia does.
5. The outline as a path from some size on.
6. The curves of the glyph read by the fragment shader (Slug).

## Decision

Chosen: option 1. It is the only one that spends texels where they are missing, and it asks the outline itself.

### §1 A field is held to its outline

`FieldFineness` is `Once`, `Twice` or `FourTimes`: how many texels lie along one of the canonical size.
`generate_msdf` makes the field at the canonical size and reads it as the shader does, the channels mixed between the
texels and then their median, every half a texel along the outline. There it has to be a half. Where a piece of the
outline of more than three texels strays by more than 0.05 of a canonical texel, the field is made again twice as
fine, then four times. The three texels are for contours that meet in a point, where no field is right however fine
it is. A texel that lies where it should takes half of itself from the piece before it and does not end it, since the
edge of a thin slanted stroke is right wherever it passes a texel.

A piece is weighed by its length and not by its share of the outline, so a hairline in a heavy letter is held to it as
one in a thin face is.

The outline is that of the shape the contours fill together (ADR-0413 §3), so an edge inside it is not asked for.
A field that no longer fits `MAX_MSDF_AXIS` or `MAX_MSDF_SEGMENTS` is not made, and the glyph keeps the finest before
it.

### §2 The image says how fine it is, the key does not

`GlyphContent::Msdf(FieldFineness)` carries it from the rasteriser to the slot. The key of a glyph stays the one of
ADR-0430, so a caller knows nothing of it and a zoom keeps one slot a glyph. The range is four texels of the canonical
size at every fineness: the ramp of an edge, a synthetic bold and a shadow read the same distances from each.

An instance carries it in the two bits that say in what order the stripes of a grid glyph lie, which a field never
has. A quad covers the slot's own texels, its linear part is divided by the fineness, and the shader multiplies the
pixels a texel covers and divides the place of a gradient by it (`fieldFineness`).

### §3 A page without room goes back to canonical fields

A page of 4096 by 4096 texels, the largest a device may allow, holds about 4 000 ideographs as canonical fields, 1 000
twice as fine and 250 four times. A rasteriser answers two questions, `rasterize` and `rasterize_compact`, whose
field is canonical whatever the letter. Once a finer field finds no room the atlas asks the second. Where a letter is
left out for all that, the atlas gives back every glyph as the frame ends, asks for compact ones from there until it is
reset, and its window owes a frame, as it does for any glyph left out that has room (ADR-0511 §2). So a page of more
thin letters than fit shows each of them, less exactly.

### Targets

| Target | Bar | Held by |
|---|---|---|
| How far a ring and a slanted stroke of 4, 0.95 and 0.4 texels are drawn from their outline | under 0.1 of a canonical texel | `a_thin_letter_is_drawn_along_its_outline` (`crates/flui-painting/src/glyphs/msdf/drawn_edge.rs`) |
| Their fields | canonical, twice, four times as fine | the same test |
| A stroke of 0.95 and of 0.4 of a texel at 400 pixels an em against the same path, at rest and turned, black and in a gradient | every edge within 0.4 of a pixel, every colour within 3 of 255 | `a_thin_letter_drawn_large_lies_where_its_outline_does` (`crates/flui-engine/src/tests/thin_letter_readback.rs`) |
| A hairline 6 texels long in a letter of heavy bars; squares that meet at their corners | a finer field; a canonical one | `a_hairline_in_a_heavy_letter_is_held_to_its_outline` |
| An outline 2^26 texels from the origin | read inside its field | `a_letter_far_from_the_origin_is_read_inside_its_field` |
| 200 letters whose finer fields fill a page after 64 | all shown in the second frame | `a_page_without_room_for_finer_fields_holds_every_letter_as_a_canonical_one` (`crates/flui-engine/src/resources/glyph_atlas/tests.rs`) |
| Misses of a zoom after its second frame | 0 | `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place` |

### Consequences

- Good, because Inter Thin strays 0.03 of a texel where it strayed 0.26.
- Good, because a face pays for its hairlines alone. Of about 150 glyphs of each face, evenly picked:

  | Face | Finer | Bytes of the fields |
  |---|---|---|
  | Roboto, Material Icons | 2, 1 | 1.04, 1.02 times |
  | Inter Regular, ExtraLight, Black | 6, 11, 14 | 1.3, 1.3, 1.7 |
  | Inter Thin | 135 | 3.8 |
  | CupertinoIcons | 8 | 1.2 |
  | IPA Gothic, Shippori Mincho, Zen Antique | 16, 53, 69 | 1.3, 2.2, 3.2 |
  | Bodoni Moda | 129 | 3.9 |

- Bad, because a finer field is made after the coarser ones: about 3 ms against 0.6 ms for a letter of Inter Thin with
  one twice as fine (2.3 GHz Xeon), and one four times as fine is made third, over sixteen times the texels. It is
  made once a glyph while the atlas holds it.
- Bad, because the size on the screen does not count: small text of a thin face under a zoom has finer fields too.
- Bad, because an atlas that was crowded once draws thin letters off their outline until it is reset.
- Bad, because an edge may stay 0.05 of a texel off its outline, 0.4 of a pixel at 400 pixels an em, which shows in a
  stroke of three pixels. No field holds a stroke of a quarter of a texel (5 units of 1000) so well: a ring of
  that strays 0.11.

### Confirmation

The first and the third test of Targets fail where a field stays canonical, the third where a finer one is read as if it
were canonical, and the page test where the finer ones keep their room.

## Pros and cons of the options

### 1. The field read back along its outline (chosen)

- Good, because no property of the face has to foretell it: a hairline in a serif face, an icon and a thin weight are
  one case.
- Good, because reading it back is a small part of making it: one read every half a texel of outline.
- Bad, because a finer field is found by making the coarser one first.

### 2. A larger size for every field

- Good, because it is one constant.
- Bad, because 96 texels an em is four times the bytes for every letter, and Roboto gains nothing.

### 3. A larger size for a light weight

- Good, because the size is known before the field is made.
- Bad, because `usWeightClass` is what an author wrote. `CupertinoIcons` says 400, a high
  contrast serif has hairlines at 400, and most letters of an ExtraLight need nothing.

### 4. Several sizes by the size on the screen

- Good, because a letter on a small zoom keeps a small field. Skia has fields of 32, 72 and 162 pixels, and of 256
  on macOS.
- Bad, because a zoom crosses each size and makes every glyph again on that frame, the defect ADR-0430 removed.

### 5. The outline as a path from some size on

- Good, because a path is exact at any size.
- Bad, because a zoom changes from one form to the other in the middle, and a headline makes the tiles of
  every letter again while it turns or grows, where a field is one quad.

### 6. The curves read by the fragment shader

- Good, because it is exact at any size, with no atlas.
- Bad, because it is a pipeline, a buffer of curves and a shader that walks them for the letters alone; ADR-0430
  option 5 keeps it as what would replace fields.
