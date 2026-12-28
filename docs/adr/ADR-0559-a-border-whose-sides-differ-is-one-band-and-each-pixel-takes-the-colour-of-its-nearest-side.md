# ADR-0559: A border whose sides differ is one band, and each pixel takes the colour of its nearest side

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-28
- **Related:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (§1: the instance the band is drawn with),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (§4 and §5: the edges and the widths on the device grid),
  [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  (what a display list command holds)
- **Sources:** Firefox `gfx/wr/webrender/res/cs_border_segment.glsl`
  (`arai.searchfox.org/firefox-main`, read 2026-12-28); Blink
  `chromium/src@d9019bdca3200c4bab868422c6d374175555bcc4
  third_party/WebKit/Source/core/paint/BoxBorderPainter.cpp` (`colorsMatchAtCorner`,
  `clipBorderSidePolygon`); Flutter `BoxBorder.paintNonUniformBorder` (api.flutter.dev, read
  2026-12-28)

## Context and problem statement

A `Border` gives each side a colour and a width of its own, and a `BoxDecoration` or a `TableBorder`
rounds its corners. A border of one colour is a ring between two rounded boxes. For one of several
colours the painter had no such shape: it ignored the radius and filled four rectangles, whose
corners belong whole to the top and the bottom side, and on a `BoxShape::Circle` it painted nothing
and logged a warning. Flutter has the same limit: `paintNonUniformBorder` takes one colour. What does
`flui-painting` record for such a border, and what does `flui-engine` draw, so that every radius,
width and colour CSS allows is drawn without a seam between two sides?

## Decision drivers

- Two sides share the pixels of their joint. Sides drawn one after another each cover a part of such
  a pixel, and what is under the border shows through the rest.
- A translucent side covers its pixels once.
- A border costs one instance beside its box, as one of one colour does (ADR-0427), and the instance
  of a fill or a ring does not grow.
- The common border whose sides do not meet, a divider under a header, stays a rectangle.

## Considered options

1. Four sides, each the ring cut by the quadrilateral of its side (Blink's `BoxBorderPainter`): needs
   no new command, but each joint is two antialiased cuts, so half of each pixel on it lets a quarter
   of the background through; Blink orders the sides and groups them in layers to hide that.
2. Corners as segments of their own, rasterized into a cache and composed (WebRender's
   `cs_border_segment`): one shader mixes the two colours of a corner across the line of its joint,
   so no background shows, but a border is up to eight segments and a cache entry for each size.
3. One command and one instance for the whole band, whose shader gives each pixel the colour of the
   side it is nearest to, relative to the width of that side.
4. The ring of one colour under a conic gradient with hard stops: no new command, but the joints of a
   box that is not square, or of uneven widths, do not run through one centre.

## Decision

Chosen option: 3, because the joint is mixed inside one draw as in option 2, with no segments and no
cache, and a rotated or stretched border needs no other path.

`flui-painting` records `DrawOp::Border { band: PayloadId<BorderBand> }`, where

```rust
pub struct BorderBand {
    pub outer: RRect,
    pub widths: EdgeInsets,
    pub colors: [Color; 4], // left, top, right, bottom
    pub edges: EdgePlacement,
}
```

- **The shape.** The band is `outer` less the hole its widths leave, each corner of the hole less the
  widths beside it; a hole without area leaves the whole of `outer`. The hole is derived
  (`BorderBand::hole`), never recorded, so it cannot leave its box. The engine covers a hole that an
  arc cuts and that is under two device pixels on both axes; a ring with such a hole is cut as a path
  (ADR-0427 §1), which has no colours by side.
- **The colour.** A point has the colour of the side in which its depth, the distance from that side
  of `outer` over the side's width, is least. A joint is therefore the line through the corner of
  the box and the corner of the hole, where browsers draw it, and a side without a width takes no point.
- **The grid.** `edges` is `AsRecorded` for the band about a circle of one colour, whose fill is drawn where it stands
  (ADR-0425 §4). The edges of any other band are fitted as a ring's.
- **When.** `BoxDecoration` and `TableBorder` record a band where two sides of different colours meet,
  where sides of different colours stand under a radius, and for a circle's sides that differ in
  width, colour or alignment. Any other border keeps its cheaper draw: a ring for even sides and for one colour
  under a radius, a stroked circle for a circle's even sides, and a rectangle for each side else.

`flui-engine` draws the band as one `EllipticalRectInstance` with `ELLIPTICAL_FLAG_SIDES`. The
instance keeps its 148 bytes: the shader derives the radii of the hole from the widths, and the eight
words that carry those radii for a ring hold the four colours as half floats, which keep the wide
gamut an 8-bit colour would lose. The colours of two sides are mixed over one pixel across their
joint, premultiplied.

### Consequences

- Good, because a border of any colours, widths and corners is one draw in the batch its neighbours
  share, and no seam shows along a joint.
- Good, because a circle's uneven border is no longer a tessellated path.
- Bad, because the shader of every elliptical box holds the branch for sides, though a fill and a
  ring take the other way at a flag that is one value for the whole instance.
- Bad, because the coverage of an edge and the mix of a joint are separate, so a pixel that both cross
  is up to about a quarter of the range off the area each colour has there.
- Neutral, because a dashed or a gradient border is not covered: neither exists as a border style.

### Confirmation

- The compiler: `DrawOp` is matched without a wildcard by the engine's routing and by the damage,
  finite-value and fingerprint walks of the display list; `EllipticalRectInstance` has a `const` size
  assertion.
- `each_side_of_a_border_is_drawn_in_its_colour`
  (`crates/flui-engine/src/tests/decoration_edge_readback.rs`) holds every pixel of fourteen borders,
  upright, turned and stretched, to the definition above, and
  `a_one_logical_pixel_border_is_one_device_pixel` (`stroke_width_readback.rs`) holds the edges of a
  band to the device grid at fractional ratios and origins.
- `the_colours_of_a_band_keep_a_wide_gamut` holds the half floats.
- `a_border_of_several_colors_is_one_band_where_its_sides_meet` and
  `a_circle_border_of_sides_that_differ_is_one_band`
  (`crates/flui-painting/tests/decoration_unit.rs`) hold which border is recorded as what.

## Pros and cons of the options

### 1. Four sides cut by quadrilaterals

- Good, because the display list and the engine have every piece of it.
- Bad, because the background shows through the joints, unless each border is a layer of its own.

### 2. Corner segments in a cache

- Good, because the shader sees two colours at most, and a scrolled border is copied from the cache.
- Bad, because a border whose size animates fills the cache with sizes drawn once, and a segment
  rasterized upright is resampled under a rotation.

### 3. One band, coloured by its nearest side

- Good, because a border is one instance under any map, and its definition is short enough for a test
  to hold every pixel to it.
- Bad, because the shader reads four sides at every pixel of the band.

### 4. A ring under a conic gradient

- Good, because it needs no new command and no new shader.
- Bad, because its joints meet in one centre, which they do in a square box of even widths only.
