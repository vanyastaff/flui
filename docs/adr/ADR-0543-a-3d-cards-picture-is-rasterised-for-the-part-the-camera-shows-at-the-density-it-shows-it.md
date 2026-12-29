# ADR-0543: A 3D card's picture is rasterised for the part of the card the camera shows, at the density it shows it

- **Status:** Implemented (2026-12-26)
- **Date:** 2026-12-26
- **Revised:** 2026-12-29: the part shown and its density are read from `flui_painting::scene3d::ShownPart`
- **Related:**
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the glyph route a card's text takes, and the gap this closes),
  [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  §2 (a layer under a camera, whose input is sized from its output's preimage),
  [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)
  §3 (a mesh's surface, whose density is that of ADR-0567),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the memory a surface is counted in)
- **Sources:** `chromium/src` main on 2026-12-26, `cc/layers/layer_impl.cc:1009-1072` and
  `ui/gfx/geometry/transform_util.cc:181-184`; Apple, "Drawing sharp layer-based content in
  visionOS", <https://developer.apple.com/documentation/visionos/drawing-sharp-layer-based-content>

## Context and problem statement

A `Card3d` of a `CardScene3d` holds a display list. The engine records the list into an offscreen
and draws the card as a quad that samples it (`crates/flui-engine/src/painter/scene3d.rs`,
`replay/scene3d/cards.rs`). At `45c91f56` that offscreen has the card's logical size times the
device scale of the scene's box, whatever the camera shows of the card:

- a card brought near the camera, or a scene seen through a long lens, magnifies the offscreen, and
  its text softens (the gap ADR-0430 left);
- a card turned away or far off is drawn from more texels than it shows, sampled without a mip
  chain, so its text shimmers as it turns;
- a card outside the view is rasterised all the same;
- a side past 4 096 texels is cut to 4 096.

The list is also recorded without the scale: under a device scale of 2 it fills a quarter of its
offscreen, and past the limit on a side what does not fit is lost.

How large is a card's offscreen, and what of the card does it hold?

## Decision drivers

- **Sharp at any magnification.** Text on a card has a texel for every device pixel it covers,
  however near the camera stands.
- **Cost follows what is shown, not how near it is.** Neither the zoom nor the size of a card sets
  how many texels a frame fills.
- **A moving camera does not make a texture a frame.** The texture pool lends by exact size, so a size
  that follows the camera continuously misses it every frame.
- **No state between frames.** A record is a function of the frame (ADR-0473 keeps the one image
  worth keeping), so there is no hysteresis to carry.
- **The authored form stays.** An application names a card's size and content and no density.

## Considered options

1. The offscreen of the whole card, at the largest magnification of its corners.
2. The offscreen of the part of the card the view shows, at the density it shows it there, on each axis.
3. The offscreen of the whole card at its device scale, supersampled by at most 2, as ADR-0437 does
   for a layer.
4. Distance-field glyphs drawn as geometry in the scene's own pass.

## Decision

Chosen option: 2, because it alone meets the first two drivers together: option 1 is as sharp and its
cost grows with the square of the zoom, option 3 bounds the cost and softens past 2.

### §1 The shown part and its density

`record::card_window` states what a card's offscreen holds:

```rust
/// The part of a card a view shows, in the card's units, and the most device
/// pixels a unit along each axis covers there.
pub(crate) struct ShownPart { min: DVec2, max: DVec2, density: DVec2 }
impl ShownPart {
    pub(crate) fn of(size: DVec2, transform: &Matrix4, view: &CardView) -> Option<Self>;
    pub(crate) fn union(self, other: Self) -> Self;
}

/// The texels of a card its offscreen holds.
pub(crate) struct CardWindow { card: DVec2, origin: DVec2, size: DVec2, /* … */ }
impl CardWindow {
    pub(crate) fn over(shown: ShownPart, size: DVec2, view: &CardView, max_side: f64) -> Self;
}
```

The card's rectangle is carried to clip space by the camera and the card's transform and cut by the six
planes of the view volume before any divide, as the rasteriser cuts it, so a corner at or behind the
camera reaches no arithmetic. A card with nothing left has no part: it is neither recorded nor drawn.

The density of an axis is the largest length, in device pixels, a logical unit along it is shown at,
read from the projection's Jacobian along the edges of the part that is left. The two axes are read
apart: a card turned about Y is narrow and tall, and one density would fill texels for pixels that do
not exist. The largest is on an edge of the part, since the length is convex along any line of one depth. Along
an edge it is the length of a vector linear in the way along the edge over the square of a depth linear in
it, so its peak is at an end or at a root of one quadratic, and it is computed, not sampled.

### §2 Steps

A density is the scale of the scene's box times a power of the fourth root of two, the least one that
is enough, so an offscreen is oversampled by at most 1.19 on an axis. An axis within a hundredth of
the box's own scale has that scale. The window's edges lie on multiples of 64 texels, or at the
card's own edge, with a texel of filtering past the part shown. A camera that moves within a step asks
the pool for the same few sizes, and one that goes to and fro across a step's edge finds both there.

The whole card is a whole number of texels, and the density is that number over the card's size, in the
recording's map and in the quad's `uv` alike, so the card's edge lies on a texel's edge.

### §3 Bounds

The shown part has at most four texels for each device pixel of the scene's box, or the texels the box's own scale
gives it where those are more, as they are for a plane that runs off to the horizon. No window has a side
past the device's limit or 4 096 texels, and a whole card has at most 65 536 texels on a side, where the
quad's `f32` coordinates still tell a hundredth of a texel. A density over a bound is the one that
fits it, not the step below, and the bound on texels leaves an axis at least the box's own scale where
it asked for that much, which the other axis pays for down to the same scale. A card left with fewer
texels than pixels counts among the frame's
clamped surfaces (`scene3d_viewports_clamped`, ADR-0473 §4).

### §4 What draws it

The list is recorded under the window's map (the density, then the window's origin). The background
and the card's fragment program cover the card's own rectangle under the same map: `uv` runs over the
whole card, and `frag_coord` is a texel of the offscreen. The quad maps its `uv` to the window
(`ProjectiveCardUniforms::texture_uv`).

A card that faces the view at the scene's own scale, its axes along the device's, records at rest, so its content
snaps to the grid as flat content does. A card rolled in its own plane or mirrored does not.
Any other records as under a moving transform (`Motion::Moving`): no texel of it is
a pixel, so its glyphs are the canonical distance fields ADR-0430 §1 gives a projection, one slot of the
atlas for a glyph however the camera moves.

Cards of one group that hold one list, one size and one background share one offscreen, over the union of their
parts at the greatest density of each axis, where it serves them as well as one each: it has no more texels than
theirs together, no bound of §3 leaves it a density one of them has alone, and a card at rest among them stays at rest.
A card is held against each offscreen its list has so far. A card far off that shows the whole
list beside one at the camera that shows a corner of it has an offscreen of its own, or the bound would blur the
near one. A list that itself holds a live picture in a scene is always shared: apart, cards nested in cards to
the depth limit would
be recorded once for each path to them, and shared they are recorded once a depth.

A material's live picture (`PbrMaterial::try_live_2d_surface`) keeps the size its author names in
texels. Past the limit on a side it is recorded under the scale that fits it, whole.

### Consequences

- Good, because text on a card is as sharp under a camera a hand away as it is flat.
- Good, because a card drawn past the edges of its view costs its view's pixels, and one outside it
  costs nothing.
- Good, because a card turned away is rasterised narrow, with the analytic edges of the 2D
  pipelines, in place of sampling a wide offscreen at a fraction of its texels.
- Bad, because a plane seen at a grazing angle asks for more than the bounds give, and is softer near the
  camera than its pixels, and it is sampled without a mip chain at its far end. An ordinary turn of a
  card that overfills its view can reach the bound on texels too: 1 200 by 800 units turned by 45° in
  a box of 800 by 600 has about seven texels for eight pixels on each axis.
- Bad, because a scene nested in a card's picture is drawn whole, at the density the window asks for, up
  to 4 096 texels a side: only the outer picture is cut to what is shown.
- Bad, because cards of one list that holds a live picture in a scene share an offscreen of all between their parts, under one bound:
  one of them far off softens one near the camera.
- Bad, because a fragment program that draws by `frag_coord` moves when the window does; one that
  draws by `uv` does not.
- Neutral, because a card whose size is no whole number of device pixels has two densities a little
  apart, and its text is distance fields at rest too.
- Neutral, because a mesh's live surface is rasterised whole: a mesh maps its `uv` freely, so what it shows of
  a surface is a question for each of its triangles
  ([ADR-0567](ADR-0567-a-meshs-live-surface-is-rasterised-at-the-size-the-camera-shows-it.md)).

### Confirmation

- `record::card_window` tests: §1 by `a_card_has_a_texel_for_every_pixel_and_few_more`, which measures
  each axis of seven poses apart from the code under test, and
  `a_card_outside_the_view_or_behind_the_camera_has_no_window`; §2 by
  `a_camera_within_a_step_asks_for_one_size` and `a_near_card_keeps_the_part_shown`; §3 by
  `a_part_has_the_texels_its_bound_allows`, `a_floor_that_crosses_the_cameras_plane_stays_in_bounds`,
  `a_side_at_the_limit_keeps_what_fits` and
  `a_whole_card_stays_within_its_coordinates`.
- `tests::card_scene_readback`: `a_card_shows_its_picture_where_a_hit_finds_it` compares each pixel of a
  card near, off centre, turned and shared with the point `CardScene3d::raycast` finds there;
  `a_cards_program_runs_over_the_whole_card`; `a_card_shows_its_whole_picture_under_a_device_scale`;
  `text_on_a_near_tilted_card_is_as_sharp_as_flat_text`.
- `painter::tests::card_pictures`: `cards_of_one_list_record_it_once`, `a_far_card_takes_nothing_from_a_near_one` and
  `a_live_picture_past_the_limit_is_recorded_whole` (§4).
- `record::card_window::tests::a_card_rolled_in_its_plane_does_not_rest` (§4).
- `a_clamped_scene_is_counted_each_frame_and_warned_once`: the card it counts is a floor at a grazing
  angle.

## Pros and cons of the options

### 1. The whole card at the largest magnification

- Good, because the quad's `uv` stays the card's and the offscreen needs no origin.
- Bad, because the texels grow with the square of the zoom: a card of 360 by 640 logical pixels at a
  device scale of 3 and a zoom of 2 is 2 160 by 3 840, 33 MB, of which the screen shows a quarter; past
  4 096 it softens again.

### 2. The shown part at its density

- Good, because the zoom drops out: a nearer card shows less of itself at more texels a unit.
- Good, because the cut that finds the part also finds a card that shows nothing.
- Bad, because the window is one more input of the offscreen's key and one more value of the quad's
  uniform.

### 3. The whole card, supersampled by at most 2

- Good, because it is one constant, and what the engine does for a layer under a camera.
- Bad, because it softens past 2, and fills four times the texels for a card half of which is far off.

### 4. Distance-field glyphs in the scene's pass

- Good, because a glyph has no resolution to choose.
- Bad, because a card is a whole display list: its shapes, images, clips and effects would each need a
  form that writes the scene's depth and its translucent targets, or a card's text would be drawn apart
  from what lies over it.

## More information

- Chromium takes one scale for a layer under a perspective: the larger side of the unit square at the
  layer's origin, rounded to a whole number "to prevent jitter when animating the transform", at least
  the page's own and capped so that five tiles cover a side (`cc/layers/layer_impl.cc:1020-1058`). The
  square at the origin says nothing of the corner nearest the camera, and the cap softens a large
  layer whose middle fills the screen.
- visionOS redraws a layer's captured drawing commands at 2 to 8 times its size as the person looks at
  it, and asks the application to opt in and to keep its layers small, since the whole layer is drawn at
  that size.
- Revisit when a widget draws cards of this kind in numbers: the windows of many small cards could
  share one texture.
