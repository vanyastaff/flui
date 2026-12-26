# ADR-0545: A draw's blur is measured in its own space, and the map carries it whole

- **Status:** Implemented (2026-12-26)
- **Date:** 2026-12-26
- **Supersedes:**
  [ADR-0479](ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md)
  §1 and §3 (the shape's axes scaled to device pixels under a Gaussian alike along them, and its
  error under a shear);
  [ADR-0309](ADR-0309-every-text-paint-attribute-crosses-the-display-list.md) §4 for the engine's
  conversion of a text shadow's sigma by the transform's largest scale only;
  [ADR-0428](ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md) for
  §1's deviation of each axis and §2's two axis passes, where a blur leans across the device's axes;
  [ADR-0455](ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md) §2 for the
  conformal map its analytic route asks for and the path route's deviation of each device axis alone;
  [ADR-0517](ADR-0517-a-stored-bound-holds-under-any-upright-scale-above-its-node-and-a-blurs-reach-is-kept-beside-it.md)
  for what is kept of a blur beside a stored bound
- **Related:**
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) §5 (an image
  filter's blur, carried by the map in the same way)
- **Sources:** `flutter/flutter@3.50.3` `engine/src/flutter/impeller/display_list/canvas.cc:756-773`
  (a path's blur mesh, by the longest basis), `:788-801` and `:879-892` (a rounded rectangle's blur,
  built from the stated sigma and drawn under the current transform),
  `impeller/display_list/dl_dispatcher.cc:911-918` (an elevation's sigma over the map's y scale)

## Context and problem statement

A shadow of a box, of an elevation or of text, and a mask filter, blur what they draw by a Gaussian of
sigma logical pixels. Under a map that turns alike or scales both axes alike, every reading of that
sigma gives one picture. Under a scale of the axes apart or a shear they part, and the engine had three:

| Draw | The Gaussian on the device |
|---|---|
| A box's shadow, an elevation's, a text's | As wide on both axes as the map's longer column |
| A mask filter of a shape under an uneven map, of a path, of a line | Each device axis by the length of the map's row, with no covariance between them |
| An image filter over a layer | The covariance the map makes of the stated one (ADR-0447 §5) |

A box squeezed to a tenth of its height by a page transition cast a shadow ten times as tall as the
picture it was squeezed from. The analytic instance took the shape's own axes for the device's, so
under a shear it drew right angles for the shape's corners: 35.6 levels of 255 off at a shear of 1.
A mask blur left the analytic instance for two offscreen passes as soon as the scales parted.

What does the map make of a draw's blur, and how is that drawn by one instance or by two passes?

## Decision drivers

- A picture under a map is that picture mapped: a card scaled as a layer that is a texture and a card
  drawn at that scale show one shadow.
- One rule for every blur, whichever route draws it.
- A shape's blur stays one instance with no offscreen pass, under every affine map.
- A bound that holds the blur in the draw's own space holds it on the surface, with nothing kept
  beside it.

## Considered options

1. The map carries the Gaussian with the shape.
2. The Gaussian is alike along both device axes, by the longest scale of the map.
3. Each device axis takes its own sigma, without the covariance.
4. A shadow is a light's and stays alike on the device, a mask filter is the picture's and is carried.

## Decision

Chosen option: 1, because it is the only one under which a draw's picture does not depend on the route
that draws it, and because it is also the least to compute: a convolution carried by a map is the
convolution at the place the inverse map takes the pixel to.

### §1 One reading

```rust
// crates/flui-engine/src/record/state_stack.rs
impl GpuStateStack {
    /// None where the blur has no finite, positive deviation along both device axes.
    pub(crate) fn carried_blur(&self, sigma: f64) -> Option<DeviceKernel>;
}
```

The deviation of every blur a draw carries along the device axes, and the covariance between them, are
`ImageFilter::device_sigma`'s for the current transform: for its linear part `M` and a sigma `σ`, the
covariance is `σ² · M · Mᵀ`. No route reads a scale of the map for a blur otherwise.

An elevation's shadow lands half an elevation away in the path's own space, towards what the map takes
lowest on the device: at half the lowest point of the blur's ellipse, `(½ρσ_x, ½σ_y)`. Under a turn and
under a scale alike that is ADR-0428's half an elevation straight down the screen. A light above the
screen would drop it straight down under every map, but a shift no length of the path's space bounds
would leave §3 without a rule for it.

### §2 The routes

- **A shape** (a rectangle, rounded or not, a rounded superellipse, an oval) is one instance of
  `shadow.wgsl` under every invertible affine map, an elevation's and a box's shadow and a mask filter's
  solid `SrcOver` fill alike. The instance holds the sigma in the shape's units, and the shader
  evaluates the routes of ADR-0479 §2 in the shape's space at the pixel's place there. What that record
  measures of them holds under every map, since both the shape and the Gaussian are the ones measured.
  A blur below a sixty-fourth of a pixel along both axes is drawn as the shape's own anti-aliased edge.
- **A path** keeps the two passes of ADR-0428 §2. Where the blur leans across the device axes the first
  runs along the axis of the smaller deviation, by what the second does not carry, and the second along
  the line `(ρ·σ_beside / σ_along, 1)` with the larger one (`BlurPass::pair`). The two hold the stated
  covariance. The line's taps lie on a texel along one axis and at most a texel apart along the other,
  between two texels of which they read a share of both.
  A leaning blur is drawn in texels fine enough for its shorter way across the line, `σ·√(1-ρ²)`, but no
  finer than a twenty-fourth of its length along an axis, and every tile lies on the pixels it is composited to.
  `BlurKernel` (ADR-0447 §5) splits the same covariance for an image filter, over an input that exists and is
  halved. Here the silhouette is drawn straight into the tile's texels, so there is no halving to take the
  variance of, and two passes are the frame graph's fixed chain for a path.
- **Text** opens the layer filter an image filter's blur is, with the correlation, each deviation at most
  64 device pixels (ADR-0309 §3).

### §3 The bounds

```rust
// crates/flui-painting/src/display_list/command_ops.rs
pub enum DamageExtent { Bounded(Rect<f64>), Unbounded }
```

A blur of sigma `σ` reaches `3σ` in the draw's space, and an elevation's shadow half an elevation more.
What the map makes of the box grown by that there holds the blur on the surface, so a bound keeps the
reach in its rect alone, as it does a stroke's width: `DamageExtent`, the scopes and stored bounds of
`flui-layer`, a chunk and the contrast audit of `flui-rendering` have no length of a blur beside their
rect. A clip cuts a blurred draw as it cuts sharp ink, by the strip rule of ADR-0517, and a node whose
child begins to blur, or draws a blur in, is refitted as for any other change of what the child draws.

### Consequences

- Good, because a mask filter of a shape under an uneven map or a shear is one instance where it was three
  passes and a composite.
- Good, because a shear and a stretch are as exact as an upright shape, with the errors ADR-0479 measures for
  each kind of corner.
- Good, because the shader loses its frame, and the engine the check for a conformal map and two readings
  of its scale.
- Good, because a stored bound, a scope and a chunk lose a number, and a bound under a scale of the axes apart
  is as tight as the picture where it was the longer axis's on both.
- Neutral, because a shadow squeezed along one axis is squeezed with its box. An application that wants a
  shadow of one width around a stretched card draws the card at its size and does not stretch it.
- Bad, because a tap of the line reads two texels, and the texels of a thin leaning blur are finer: a wide one takes
  up to three and a half times the reads for each texel of an upright one, over up to nine times the texels. No
  device has timed it.
- Bad, because a blur squeezed to less than a pixel along one axis has an edge there with no
  anti-aliasing, as a blur of so small a sigma has upright.

### Confirmation

- `shape_shadow_readback::a_shapes_blur_is_carried_by_its_map`: a sharp, a mixed and a quartic shape
  through a mask filter and as an elevation, under a stretch, a shear of 1, a turned stretch and a
  mirrored shear, against the convolution computed in the test.
- `shape_shadow_readback::shapes_and_paths_blur_alike_under_any_map`: the shape's instance and the path's
  passes within 8 levels under a stretch, a shear, a turned stretch and a turned thin one.
- `shape_shadow_readback::a_box_shadow_is_the_convolution_of_its_silhouette`: a box's shadow, under a
  turned stretch too.
- `replay::path_shadow::two_passes_hold_the_covariance_of_a_leaning_blur`: the two passes'
  sums. `a_leaning_blur_takes_the_texel_of_its_shorter_way` and `a_tile_lies_on_the_pixels_of_its_target`, the same
  file: the tile.
- `paragraph_readback::text_shadows_read_back`, its row `a_text_shadows_blur_is_carried_by_its_map`: a text's shadow is the picture of its
  glyphs under an image filter of that sigma, under a turned stretch.
- `a_pixel_that_shows_ink_through_a_clip_is_never_lost` (`crates/flui-layer/tests/clipped_ink.rs`): every pixel
  a carried blur shows through a clip is damaged and culled in, under random maps in, above and between the
  nodes. `a_blur_under_a_scale_of_the_axes_apart_is_scaled_with_its_box` (`scene_damage.rs`): and no pixel the
  longer axis would have added.

## Pros and cons of the options

### 1. The map carries the Gaussian

- Good, because a draw, the same draw in a texture, and an image filter over it agree.
- Good, because it needs no frame, no conformal case and no bound beside the box.
- Bad, because a path under a leaning map needs a pass along an oblique line.

Impeller draws a rounded rectangle with one radius for its corners this way. Any other shape's blur there is a
mesh whose width is the longest basis of the map, so its two routes part under a stretch: a card loses
its shadow's shape when one of its corners changes.

### 2. Alike on the device

- Good, because two passes along the axes draw it.
- Bad, because a squeezed card's shadow stands far out of the picture it belongs to, and changes when the
  card becomes a texture.
- Bad, because a bound in the draw's space does not hold it: the scene keeps how far each blur reaches
  beside every box, and grows the box by the rest where a map scales the axes apart (ADR-0517).

### 3. Each device axis by itself

- Good, because it is exact under every scale along the axes, and two passes along them draw it.
- Bad, because under a shear or a turned stretch it is a rounder Gaussian than the picture's.

### 4. A light's shadow, a picture's mask

- Good, because a real penumbra does not follow the card's print.
- Bad, because nothing else of the shadow is a light's: its silhouette is mapped, and so is a box's
  offset.
- Bad, because one sigma then has two meanings, by the name of the draw.
