# ADR-0525: A gradient's colours are even points a pixel mixes two of

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-30: §4 names the pixel the noise is taken at, and its amplitude is 0.4 of a step for 0.5.
- **Supersedes:** [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  §4 only in the pattern and the amplitude of the dither; its sign rule and its independence of the
  target stay
- **Related:** [ADR-0509](ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md)
  §5 and [ADR-0522](ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)
  (glyphs and paths that read the same table through a header),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (what the engine holds between frames)

## Context and problem statement

A gradient's stops stand in an `Rgba32Float` texture. Each pixel searches them for the two around it,
reads both in four loads, mixes them in the ramp's space, which is Oklab by default, and turns the
mix into straight sRGB with three powers. Then an 8x8 Bayer offset is made from the bits of its
coordinates. On a UHD 770 a full 1920 by 1080 layer of a two-stop gradient takes 1081 µs of GPU
time with DX12 and 877 with Vulkan, where one of a colour takes 159; on an RTX 3070 Ti it is 60 and
49 against 12. A page background in a gradient is an eighth of a frame at 120 Hz on the first.

Every pixel makes the same conversion of the same few colours. What does a pixel have to do itself?

## Decision drivers

- A gradient looks as `ColorRamp::color_at` says, in every space, alpha and tile mode, wide colours
  included, to less than the dither adds.
- WebGL2 and GLES 3.0: no storage buffers, four bind groups, and none free under a path or a glyph.
- An animated gradient lays its colours out anew each frame.
- The same gradient drawn twice is the same pixels: no frame differs from the next by what was cached.

## Considered options

1. Points of straight sRGB at even steps in the table of stops, as many as the ramp needs, and the
   stops themselves where points do not follow the ramp or do not pay.
2. A ramp texture of a fixed width, a row a gradient, sampled with a filter.
3. The two stops carried from the vertex stage, for a gradient of two.
4. The search and the conversion as they are, with a cheaper dither.

## Decision

Chosen option: 1.

### §1 The points

`Ramps::pack` (`record/ramps.rs`) turns a ramp into points: the straight sRGB colours at `0, 1/n, … 1`,
a texel each, where the table held two texels a stop. A pixel scales its parameter by `n`, loads the
two points around it and mixes them (`mixGradientPoints`, `stops.wgsl`). No pixel searches, divides by
an alpha or takes a power. The encoding of the stops in a gradient's flags says which of the two the
table holds, so boxes, glyphs, paths and masks read both through one function
(`interpolateGradientInSpace`) and no pipeline is added.

A premultiplied ramp has no colour where its alpha is zero. Its point there has the colour the ramp
fades to, so a fade keeps its hue to the end.

### §2 How many

`n` is the fewest steps that put a point on every stop, doubled until the middle and the quarters of
each step are within `1/1024` of the ramp, weighed by alpha: a quarter of a step of eight bits. The
middle alone is not enough, since a ramp may cross its chord there. Between the places asked for a
corner of the ramp, where it meets the edge of sRGB, may stand off a little more: over 60 000 random
ramps in each space and alpha the furthest was 1.15 times that. Two near greys take one step, an indigo
to a pink 16, black to white 64 and red to blue 256, the most there may be. The count follows the ramp
alone: it is the same in every frame.

A ramp keeps its stops where even points do not follow it: at a hard edge, with a stop no step
of 256 or fewer meets, and between saturated colours that leave sRGB on the way (blue to green).

### §3 What pays

A draw takes points only while it covers 32 pixels or more for each step: the area of its box, or of
the text's, under the transform it is drawn with. A point costs its copy into the recording, the
frame's table and the texture, and saves a pixel about 0.4 ns on the slowest GPU
measured.

Points take up to 129 of the elements a recording is allowed where two stops take two. They are taken
only while the recording is within half of that allowance, and a gradient past it keeps its stops
(`RecordingBudget::has_half_left_after`), so gradients alone never use up a frame. A frame of thousands
of large gradients and of half a million other things may still be refused where it was not before, and
a kept recording made past the half stays as it is: what shows differs by a rounding of eight bits.

The points of the ramps drawn lately are kept, 256 KiB of them in two generations and the ramp that
filled each, found by the ramp's content, so an animation of the opacity or the geometry lays out none. The critical memory
pressure lets them go with the engine's other scratch.

### §4 The dither

The dither is interleaved gradient noise (J. Jimenez, SIGGRAPH 2014) in place of the Bayer matrix: two
`fract` and a dot product, where the matrix took twenty operations on integers. Over any 8 by 8 pixels
its rounding error averages to at most 1/7 of a step. The noise is taken at the pixel of the page and not of
the attachment, so a layer drawn in part, whose texture begins at another pixel, keeps it.

The noise is at most 0.4 of a step of eight bits to either side. Direct3D lets a card write a value as any step
within 0.6 of it (`D3D12_FLOAT32_TO_INTEGER_TOLERANCE_IN_ULP`), so an opaque colour of eight bits is
written as it is. With 0.5 an RTX 3070 Ti wrote 6 % of the pixels of an even dark grey a step lower, with 0.44
still some, and with 0.4 none at any of the 256 levels. The price is a mean over 8 by 8 pixels that lies up to
1/7 of a step off the ramp for 1/16.

### Consequences

- Good, because a page in a gradient costs the GPU half to two thirds of what it did (the second
  table below), and a gradient's space and alpha cost a pixel nothing more.
- Good, because no resource, binding or pipeline is added, and a wide colour keeps its range.
- Neutral, because the pixels of every gradient move by up to a step: the noise has another pattern.
- Bad, because there are two ways to read a gradient, and a pixel that searches its stops costs what it
  did but for the dither.
- Bad, because a gradient whose colours change each frame is laid out in each, by the processor.
  An indigo to a pink takes 3.4 µs of a cloud machine's core, black to white 13 and red to blue 49.

### Confirmation

- `record::ramps::tests`: `points_follow_their_ramp` compares the mixes with `ColorRamp::color_at` at
  4001 places of thirteen ramps and holds the counts of §2;
  `a_ramp_no_even_steps_follow_keeps_its_stops`, `a_draw_takes_the_points_its_pixels_pay_for` (§3),
  `a_known_ramp_is_drawn_as_a_new_one`, `points_fill_no_more_than_half_of_a_recording` and
  `the_ramps_drawn_lately_are_known` (the bound of what is kept).
- `a_gradient_takes_points_for_the_pixels_it_covers` (`src/painter/tests/gradient_points.rs`): a box, a
  path and a text, upright and turned.
- `a_gradient_blends_as_its_ramp_says` (`src/tests/gradient_ramp_readback.rs`) reads seven kinds of fill
  back in every space and alpha, by points and by stops, asserting which, and `a_dithered_ramp_tracks_the_exact_ramp`
  (`hdr_readback.rs`) holds the mean of each 8 by 8 pixels to 0.225 of a step, 0.1 of which is for how a card may round.
- The runs of the bench on the two adapters below.

## Pros and cons of the options

GPU µs of a 1920 by 1080 layer, UHD 770 with DX12 and Vulkan, then RTX 3070 Ti with both:

| A pixel's way | UHD DX12 | UHD Vulkan | 3070 DX12 | 3070 Vulkan |
|---|---|---|---|---|
| a colour | 159 | 159 | 12 | 12 |
| the stops in Oklab, Bayer | 1081 | 877 | 60 | 49 |
| 1: points beside the stops' code, Bayer | 528 | 393 | 23 | 21 |
| 1: points alone, noise | 382 | 289 | 17 | 16 |
| 2: a sampled ramp, Bayer | 402 | 306 | 21 | 16 |
| 3: two stops carried, Bayer | 915 | 704 | 45 | 39 |

The shader as built has the stops' code beside the points and the noise, which no row of the stand has;
whole frames of 1920 by 1080 show what it costs. GPU µs before and after, from the engine's own passes:

| Frame | UHD DX12 | UHD Vulkan | 3070 DX12 | 3070 Vulkan |
|---|---|---|---|---|
| a page in a linear gradient | 2127, 1276 | 1777, 1113 | 132, 71 | 113, 68 |
| a page in a radial gradient | 2444, 1605 | 2008, 1308 | 156, 94 | 127, 81 |
| a page with a hard edge, by its stops | 2361, 2171 | 1990, 1868 | 146, 142 | 124, 121 |
| 200 cards | 3012, 2234 | 2801, 2115 | 168, 119 | 158, 128 |
| 2000 chips | 4156, 3443 | 3995, 3295 | 236, 197 | 228, 194 |
| 60 blobs of curves | 2175, 1299 | 2014, 1130 | 116, 84 | 107, 82 |

### 1. Even points in the table of stops

- Good, because it needs nothing new to bind, and the count follows the colours.
- Bad, because a mix of two loads costs 10 to 31 % more than one filtered sample.

### 2. A sampled ramp

What Vello does (512 samples a ramp in `Rgba8`, `vello_encoding` 0.8.0 `src/ramp_cache.rs`).

- Good, because it is the cheapest a pixel can have.
- Bad, because a texture and a sampler more are bound under every gradient, glyph and path, where
  WebGL2 has no group left, and a filter mixes in steps of 1/256.
- Bad, because a fixed width is wrong for most ramps: 512 texels for two greys, and a hard edge smears.

### 3. Two stops carried from the vertex stage

- Good, because it is exact and holds nothing.
- Bad, because the conversion is most of the cost and stays. Skia Graphite unrolls up to eight stops this
  way and searches a buffer or a texture for more (`src/gpu/graphite/KeyHelpers.cpp`).

### 4. A cheaper dither alone

- Good, because it is one line.
- Bad, because it saves a tenth.

## More information

A gradient that differs from its neighbours only in its geometry still writes its points again in each
recording. A table that recordings share would need the retained recordings to name what they do not
hold; it is worth it once a scene shows more upload than drawing.
