# ADR-0559: A picture between pixels covers its sides in its own draw

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-28
- **Supersedes:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §6 only, and only its rule for an image: that its quad computes no edge coverage, takes the samples of a
  `Four` pass and stays as it is in a `One` pass
- **Supersedes:** [ADR-0527](ADR-0527-a-blend-mode-is-a-factor-of-the-source-and-a-weight-of-what-is-under-it.md)
  §2 only, and only its statement that an image's coverage is its clip's alone
- **Related:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §4 (which image is drawn on whole pixels),
  [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  §2 (the read an instance carries),
  [ADR-0555](ADR-0555-a-path-filled-by-an-image-or-a-program-is-the-tiles-a-solid-one-is.md) (a path filled by
  an image)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3), read on 2026-12-28

## Context and problem statement

An image level with the axes is drawn on whole pixels (ADR-0425 §4), one that slides too. One that is turned,
sheared or being scaled is not, and its quad is four hard sides: a photograph that turns into place has steps
along each side, and one that grows does so by whole pixels while what it shows moves between them. The sides are
smooth only where a path happens to share the pass, whose four samples the quad then takes, so the same image has
two looks in one application, and the second depends on what is drawn beside it (issue #4858).

What gives a pixel on the side of a picture its coverage?

## Decision drivers

- A picture has one edge, whatever its pass, its clip, its blend mode and the device.
- Drawn over what is there, it costs a frame no pass, no mask, no attachment and no draw more, and images of one
  texture stay one call. A mode whose coverage must not fold costs what a shape under a smooth clip costs.
- An image on whole pixels, which is most of them, reads back as it did.
- The parts one picture is drawn in (repeats, slices, tiles of a large image) show no seam.
- A side takes no colour from beside its source: a neighbour in an atlas page or outside a crop.

## Considered options

1. The quad reaches a pixel past its sides and its fragment stage weighs each pixel by its distance from them.
2. The picture clipped by its own rectangle.
3. Four samples for a pass that holds such a picture, as for the triangles of a path.
4. The picture as a rectangle filled by an image shader.

## Decision

Chosen option: 1.

### §1 The sides

`SmoothSides` says which of the four sides of a quad leave parts of pixels uncovered: those where the picture
ends, of a quad that did not go through the grid, under a paint that is anti-aliased. A side two parts of a
picture share is none of them, and neither is a side of a fitted quad.

```rust
struct SmoothSides { left: bool, top: bool, right: bool, bottom: bool }

impl ImageQuad {
    fn try_new(matrix: Matrix4, dst: Rect<f64>, placed: Result<Fitted, NotSnapped>, smooth: SmoothSides) -> Option<Self>;
    /// Its sides on the outline of the whole, and no other.
    fn part(&self, fractions: [f64; 4]) -> Option<Self>;
    /// Past each smooth side by a pixel, with the place in the texture the corners have there.
    fn drawn(&self, uv: [f32; 4]) -> DrawnQuad;
}
```

The host makes the quad larger, so the corners an instance holds are the ones it is drawn at, and the frame's
order and the crop of an isolated draw read them as before. The read of the instance carries a bit a side in place
of the four low bits of a level's share, which 12 bits tell to a fraction of a step of colour. The instance stays
96 bytes.

A picture that repeats ends in its first and its last repeat, which its axis tells: a repeat of which a rounding
left the destination a billionth is none (`TileAxis`).

### §2 The coverage

The vertex stage hands on how many pixels inside each side the corner is, and the fragment stage takes, along
each axis, what is inside both sides: `clamp(d + 1/2)` of each, less one. That is the area where the side runs
along the pixel, 0.043 of a pixel from it at 45 degrees. It holds for a picture that is one quad and thinner than a
pixel between two of its sides; one whose two pairs are both closer than a pixel, a long sliver of a parallelogram,
is covered too little. A part of a picture knows its own sides alone, so repeats and slices less than a pixel high
cover too much. A side that is not smooth is told as far away, and where none is smooth the coverage is exactly 1.

Two sides that meet at a sharp angle are both near a pixel far past their corner. A pixel past the picture's box by
more than one is not covered, so what is drawn stays inside the damage of the draw, which is that box rounded
outward and a pixel.

The coverage is one with the clip's (`imageCoverage`), so every form of the shader takes it: folded, weighed
beside a second blend source, and isolated. Under a mode whose coverage must not fold, on a device of one source
and under `Plus` on every device, an image with a smooth side is drawn apart as one under a smooth clip is.

Texels are read at a place held inside the source, as for the quality an image is drawn at, so a pixel past the
side shows the picture's edge. The planes of a video are read so too, each inside the source by its own texels: a
chroma texel is two of the luma's.

### §3 What keeps hard sides

The sprites of an atlas. An application draws a map or a text of its own from them side by side, and two that
share a side would each leave a part of the pixels along it, with what is under them showing through; nothing
tells such a pair from two that stand apart. An image under a paint without anti-aliasing is drawn so as well, and
is the answer where an application lays images side by side under a turn. In a pass that has four samples for a
path's triangles such a hard side takes the share of the samples it covers, quarters of a pixel, as before.

### Consequences

- Good, because an image turned or scaled in motion has the edge a rectangle has there, in every mode and under
  every clip.
- Good, because under the modes that fold their coverage no pass, mask, attachment or call is added, and with two
  blend sources under all but `Plus`; nothing is asked of an application.
- Bad, because an image with a smooth side takes an isolation and its composite each under `Plus`, and on a device
  of one blend source under every mode that replaces or masks: fifty turned `Plus` images of one texture are fifty
  isolations where they were a call, and each part of a repeated or sliced one is its own. A target that cannot be
  read back refuses such a draw (`UnsupportedCoverageBlend`), as it refuses one under a smooth clip.
- Good, because a video and an image filled into a layout share the rule.
- Bad, because each pixel of each image takes some ten operations more, on an image without a smooth side too.
- Bad, because two images that meet under a turn leave at most a quarter of what is under them along the
  side they share, as two rectangles do.
- Neutral, because an atlas under a turn stays as it was, the four samples of a pass with a path included.

### Confirmation

- `src/tests/image_sides_readback.rs`: `a_picture_between_pixels_covers_its_sides_by_area` holds an image, a
  region, repeats, slices, a filtered image, an image beside a path and one under a mask to the area of the
  picture in each pixel under seven transforms, all but the parts to it under a pixel high, and the region to
  its own colour; `a_side_between_pixels_is_mixed_as_its_mode_mixes_the_rest` holds eleven modes to the mode's
  formula weighed by the coverage, on a device of two blend sources and of one;
  `whole_pixels_where_the_paint_or_the_atlas_asks_for_them` holds §3;
  `an_image_that_grows_has_smooth_sides_and_one_that_slides_whole_pixels` and
  `a_sharp_corner_ends_where_the_damage_of_its_picture_does` what they say.
- `each_side_of_a_turned_pattern_is_smooth_in_one_repeat_a_row` holds the repeats, whichever way their edges round.
- `a_turned_surface_has_smooth_sides` holds a video's crop beside red to a white image.
- `a_turned_image_costs_what_a_level_one_does` holds the passes, the calls and the masks of a frame, and what `Plus`
  adds.
- The golden images and readbacks of images on the grid did not move.

## Pros and cons of the options

### 1. The sides in the draw

- Good, by every driver above.
- Bad, because the instance and the fragment stage of every image know of it.

### 2. A clip

- Good, because it needs no shader: a turned rectangle is what the slot of a draw holds.
- Bad, because each image then has a row of the clip table, 160 to a segment, and images of one texture part at
  each change of a clip's chain.
- Bad, because under another rounded or turned clip the two are a mask, with a texture and a pass.

### 3. Four samples

- Good, because the quad stays as it is and the sprites of an atlas are smooth with no seam: Impeller, which
  draws an image as the texture of a rectangle, has its edge from the samples of the target
  (<https://docs.flutter.dev/perf/antialiasing>).
- Bad, because a frame with one turned photograph takes a multisampled attachment and its resolve, which ADR-0512
  and ADR-0555 took from the paths of a frame.
- Bad, because an edge has five shades, and a sliding image still moves by quarters of a pixel.

### 4. A shader fill

- Good, because the box of a fill computes its edge.
- Bad, because it draws one image a call with bind groups of its own, and reads no page of the atlas.
- Bad, because repeats, slices and the tiles of a large image are parts of one picture, whose shared sides the
  box would soften.
