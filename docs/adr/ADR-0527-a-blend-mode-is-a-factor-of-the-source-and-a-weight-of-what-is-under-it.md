# ADR-0527: A blend mode is a factor of the source and a weight of what is under it, so a shape under sixteen modes draws in the pass of its neighbours

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:**
  - [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
    §2 in full (which modes one pipeline of a shape or a gradient draws, and by what blend state).
  - [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
    §4 for the close of a segment after a tessellated draw of another mode than `SrcOver` only, and for `Screen` and
    `Multiply` among its advanced modes.
  - [ADR-0057](ADR-0057-coverage-correct-blending-is-capability-gated.md) for the form of the second blend source
    only: it is the weight of what is under the draw, not `coverage * (1 - k * alpha)`.
  - [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md) §4 for the modes a
    fill is drawn as tiles under only.
  - [ADR-0115](ADR-0115-image-source-affine-paint-boundary.md) for the
    modes an image isolates and those the portable compositor mixes only.
- **Revised:** 2026-12-24: §2 and §3 take in images and layers, whose shaders have the second source too.
  2026-12-30: §4, a gradient that lays a mask over whole pixels has no edge to mix apart; 2027-01-01: the tests are named by the module that holds them.
- **Superseded-by:** [ADR-0559](ADR-0559-a-picture-between-pixels-covers-its-sides-in-its-own-draw.md)
  for §2's statement that an image's coverage is its clip's alone only.
- **Related:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md) (the portable compositor, which keeps coverage
  apart where a blend state cannot); [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §6
  (a draw that reads what is under it widens the damage); [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  (a stroke blends a pixel once); [ADR-0510](ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md) (which runs
  change places).
- **Sources:** `google/skia@5db0949ba318d248ebc3d33c73ad1251bf95c243` (`include/core/SkBlendMode.h:53,63,64,71`,
  `src/gpu/BlendFormula.cpp:118`); `flutter/flutter@3.50.1` (`engine/src/flutter/impeller/entity/entity.h:28`,
  `entity/contents/content_context.cc:768,1448-1472`, `display_list/canvas.cc:2142`);
  [W3C Compositing and Blending Level 1](https://www.w3.org/TR/compositing-1/).

## Context and problem statement

A draw under one of the fifteen modes from `Screen` to `Luminosity` ended the pass, was drawn into a texture of its own, had
the pixels under it copied, and was mixed with them in a shader: two passes and a copy a draw.
`Screen` and `Multiply`, the two an application draws most of beside `SrcOver` (a glow, a tint over a photograph), need none
of it. With premultiplied source `s` of alpha `sa`, destination `d` of alpha `da`:

| Mode | Premultiplied result | Source factor | Weight of `d` |
|---|---|---|---|
| `Screen` | `s + d - s*d` | `1` | `1 - s` |
| `Multiply` | `s*(1 - da) + d*(1 - sa) + s*d` | `1 - da` | `1 - sa + s` |

A Porter-Duff mode was cheaper, but not by as much as it could be: a shape under any mode but `SrcOver` ended its segment, so
a page of shapes under `Plus` was a pass a shape, and a rectangle under one asked its pass for four samples though its sides
lay on pixels.

ADR-0456 §2 had one pipeline draw the seven modes whose source factor is one, by handing the blender the source term and
the weight of the destination as its two sources. The other six Porter-Duff modes kept a pipeline each, though they too
differ only in the weight once they are sorted by their source factor.

Scope: `flui-painting` (`BlendMode::coverage_class`), `flui-engine` (`shaders/keys.rs`, `pipelines/variants.rs`,
`record/batches.rs`, `record/command_ir.rs`, `replay/flush/coverage.rs`). Under which modes is a shape drawn in the pass of its
neighbours, and by how many pipelines?

| Target | Bar | Held by |
|---|---|---|
| Passes a page of shapes of one kind takes under a mode drawn in place: a rectangle, a rounded or turned one, a path, and a gradient but under `Plus` | 1, with no copy or texture, and of one sample where the shape's coverage reaches the blender (§4) | `a_shape_under_a_mode_drawn_in_place_shares_the_pass_of_its_neighbours` |
| What a sheet under `Screen`, `Plus` or `SrcAtop` costs beside one under `SrcOver`, on an RTX 3070 Ti and a UHD 770 | under 1.5 times | a run on both cards (Confirmation) |
| Pipelines for those modes, a sample count, on a device with two blend sources | 7 of a shape and 6 of each gradient kind (8 and 7 for fourteen modes before) | `the_modes_of_a_source_factor_share_a_pipeline` |
| Ten operations of every kind and mode at random over each other, on a device with two sources and on one with one | what `Color::blend` gives one after another, within six levels of 255: half a level an operation, and one more | `operations_of_every_mode_in_any_order_leave_what_color_blend_does` |
| Pixels at coverage 0, a fringe and 1, translucent source and destination, on both devices | within 2 of 255 levels | `coverage_blend_reads_back_as_specified`, `tests::gradient_blend_readback` |

## Decision drivers

- A pass and a copy cost bandwidth in proportion to the draw's area on every card and most on a tile-based one; a blend
  state costs none.
- A pipeline that does not exist costs no compile, no driver memory and no cache entry (ADR-0456).
- One rule for the coverage of every mode: the edge of a draw is `mix(d, blend(s, d), c)`.
- A device with one blend source draws the same shape.

## Considered options

1. Keep the copy for all fifteen modes.
2. Fixed blend states of one source: `Screen`, as Skia does.
3. Sort every mode by its source factor and let the fragment stage hand the blender the weight.
4. Option 3, but the exact states of one source for the modes an interface draws often.
5. Two draws of one source for `Multiply`: the first weighs the destination, the second adds the source.
6. Read the destination in the fragment stage, as Impeller does where the device has a framebuffer fetch.

## Decision

Chosen: option 4.

### §1. A mode that is a factor and a weight is drawn in place

Sixteen modes give `source term * factor + d * weight`, where the weight reads the source alone. It lies between 0 and 1 for
a colour of sRGB; of a brighter channel on a float target it is what the formula gives, but under `Screen` (§3):

| Source factor | Modes, with the weight of the destination |
|---|---|
| `1` | `Clear` 0, `Src` 0, `Dst` 1, `SrcOver` `1 - sa`, `DstIn` `sa`, `DstOut` `1 - sa`, `Plus` 1, `Modulate` `s`, `Screen` `1 - s` |
| `da` | `SrcIn` 0, `SrcAtop` `1 - sa` |
| `1 - da` | `DstOver` 1, `SrcOut` 0, `DstAtop` `sa`, `Xor` `1 - sa`, `Multiply` `1 - sa + s` |

The source term is `s`, or nothing for `Clear`, `Dst`, `DstIn`, `DstOut` and `Modulate`. `Overlay`, `Darken`, `Lighten`, the
dodge, burn and light modes, `Difference` and the four of hue, saturation, colour and luminosity take a minimum, a branch or a
quotient of the destination, and keep the copy. So does `Exclusion`: by the factor `1` its weight is `1 - 2*s`, below
nothing for a bright source, and the factor `1 - d`, by which it is `1 - s`, would be a pipeline of every kind and sample
count for one rare mode.

### §2. Two blend sources: a pipeline for each source factor

On a device with `wgpu::Features::DUAL_SOURCE_BLENDING` a pipeline's blend state can be the source factor, `Src1` and `Add`
(`weighted_blend_state`). For source term `S` and weight `W` at coverage `c` the fragment stage gives

- `src0 = c * S`
- `src1 = (1 - c) + c * W`

which is `mix(d, factor * S + d * W, c)`. One such pipeline draws every mode of its factor (`BlendKey::Weighted`), and
the draws carry the mode (`weighted_mode_number`): a path's batch in its clip uniform, a gradient in its instance flags, an
image or a layer in its instance's read (`TexelRead::blended`). The coverage of an image is that of its sides
([ADR-0559](ADR-0559-a-picture-between-pixels-covers-its-sides-in-its-own-draw.md)) and its clip, and it hands the blender its premultiplied colour as it is.

The second source costs a pixel up to three times what one does (Confirmation), so a mode is drawn by it for a reason.
`SourceFactor::of(mode)`, exhaustive over `BlendMode`, says which of the modes of §1 are:

- `Multiply` has no state of one source.
- `Clear`, `Src`, `SrcIn`, `SrcOut`, `DstIn`, `DstAtop` and `Modulate` have one that is wrong where a pixel is covered in
  part (the `Replacing` and `Masking` classes).
- `Dst`, `DstOver`, `DstOut` and `Xor` have an exact one, and share the pipelines all the same: no widget of FLUI
  draws them, and pipelines of its own cost each mode some 2 MiB of a window's memory.

`SrcOver`, `SrcAtop`, `Screen` and `Plus` have a pipeline each, of their state of one source (`BlendKey::Fixed`), on every
device. The coverage of the first three folds into the source exactly. `Plus` under a partial coverage keeps the portable
compositor on every device, since no factor undoes its clamp: a gradient, whose shader covers its own edge, always, and a
shape under a clip that cuts it smoothly.

### §3. One blend source: a state a mode, and the portable compositor for coverage

`blend_state_for` gives `Screen` `(One, OneMinusSrc)`, alpha as `SrcOver`. It is linear in the source, so coverage folds into
it exactly: `BlendMode::coverage_class` answers `Absorbing`, and every path that draws such a mode draws it by this state on
every device: images, layers, fills by an image or a program, paths in tiles.

A float target holds more than 1.0, and there the weight `1 - s` of a brighter source is below nothing: two highlights would
leave a dark spot. A draw under `Screen` into such a target holds its source to 1.0 before its coverage scales it
(`folded_entry_point`).

`Multiply` has no state of one source, so it stays `Advanced`: a device with one source mixes every draw under it with a
copy, and a fill by an image shader or a program is a layer of its own on every device (ADR-0429 §4).

The portable compositor takes only the eight modes whose coverage does not fold.

### §4. A shape under a mode drawn in place ends nothing

A draw under such a mode is recorded in the open segment, in the order it was made: no run joins an earlier one past a draw of
another mode than `SrcOver` that it meets (ADR-0510). Its edges decide what pass it asks for:

- A rectangle on whole pixels is two triangles whose sides lie on the sides of pixels (`TessEdges::OnPixels`), which one
  sample draws as four do. It asks its pass for no more, and a pass that bounds its four samples to rects (ADR-0482) draws it
  outside them. A rectangle between pixels is drawn as its path.
- A gradient that lays a mask (`Modulate`, `DstIn` or `SrcIn`: `lays_a_mask`) over a box that ends between pixels, has square
  corners and has a colour everywhere covers each of its pixels whole. It is a quad without an edge
  (`GradientForm::WholePixels`), so where its clip leaves whole pixels too a device with one source draws it by the mode's
  state, in the pass of its neighbours. A decal, and a radial gradient between two circles other than a point and a circle
  about it, may have pixels without a colour, which such a draw would blend: they keep the box with an edge. So does a
  gradient under another mode: the other `Replacing` and `Masking` ones no widget draws a gradient under, and twelve pipelines
  each would be built for them; `Plus` holds alpha to 1 on a float target only in the portable compositor.
- A path is drawn as tiles (ADR-0512) under every mode whose coverage reaches the blender exactly: with two sources each mode
  of §1 but `Plus`, with one the `Absorbing` class (`PipelineKey::for_tiles`). A mode the device does not draw in
  place is a layer of the path under `SrcOver` (ADR-0512 §4).
- The draws of a run are alike in how their edges reach the blender (`EdgeBlend`), so the passes a draw takes to keep its
  coverage apart are its own, and its neighbours stay in the segment's.
- Two operations that may be mixed apart are never one draw: together they would be mixed once where both lie. The mode alone
  says which may be, since a kept recording is entered under clips it was not made under (ADR-0304).

### Consequences

- Good, because a `Screen` or `Multiply` shape draws in the pass of its neighbours: no copy, no texture, no pass.
- Good, because a shape under `Screen`, `Plus` or `SrcAtop` costs a pixel no more than one under `SrcOver`.
- Good, because a shape takes seven blended pipelines a sample count and a gradient kind six, where they took eight and
  seven, and both draw two modes more with them.
- Good, because `Screen` draws into a target that is only a view, which no copy could be taken of, and the damage of a chunk
  that draws it is its own: it reads nothing outside it.
- Good, because a path under `Multiply` or a Porter-Duff mode is covered by area at one sample on a device with two sources.
- Bad, because `DstOver` and `Xor`, which had a state of one source, run a fragment stage that chooses by the mode and a
  blender with two sources.
- Bad, because a layer whose composite nothing cuts, under a mode one source draws exactly (`Src`, `DstIn`), is blended by
  two: 24 of them cost 11% more on a UHD 770 and 3% more on an RTX 3070 Ti. Under `Multiply` 24
  layers cost 13% more than with a copy each on the UHD, and 15% less on the RTX.
- Good, because an image or a layer under `Multiply` draws in the pass of its neighbours (ADR-0429 §4), with no copy
  and through its clip's slot, onto a target that is only a view.
- Neutral, because a fill by an image shader or a program under `Multiply` is drawn into a target and blended from it by
  the quad that shows it (ADR-0429 §4), in the pass of its neighbours, with no copy where the device has two sources: a program's module is validated
  once for every pipeline of it, and the second source needs a module of its own.
- Good, because a layer masked by a gradient (`ShaderMask`), whose mask lies on whole pixels, shares its target and its pass
  on a device with one source too: a page of 24 such cards is 2 passes, and was 50.
- Bad, because a device with one source builds 36 pipelines a format more for it, those of three modes.
- Bad, because a gradient under `Plus`, whose edge always has a coverage of its own, still takes passes of its own.
- Bad, because a device with one source builds 35 pipelines a format more, those of `Screen`.
- Bad, because a segment with a rectangle, a shape or a gradient under another mode than `SrcOver` has no early depth pass
  (`is_drawn_among_occluders`): what such a draw used to cut into two segments, each with a depth pass
  of its own, is one segment without. Not measured.
- Neutral, because the triangles of one mesh that lie over each other blend one after another under `Screen` and `Multiply`,
  as they do under `Plus` and in Skia; drawn apart they were laid over each other first, which a device with one source
  still does under `Multiply`. So do the sprites of one atlas.
- Neutral, because a float target clamps nothing: `Screen` of a source up to 1.0 over a brighter destination keeps the part
  above 1.0, which the shader cut, and a transparent source leaves a highlight as it was. A source above 1.0 leaves white.
  `Multiply` by white leaves a highlight as it was with two sources, and cuts it to 1.0 through the copy.
- Neutral, because a layer under `Plus` in a pass of four samples is added to each sample, clamped there and
  averaged after, as images are: over an edge that half covers a pixel 0.5 gives 0.75, where a pass past the resolve gave
  1.0. The other modes are linear in what is under them, so the average is the same.

### Confirmation

- `SourceFactor::of` is an exhaustive match: a new mode does not compile until it is sorted, and
  `a_mode_takes_a_second_source_unless_one_draws_it_or_no_factor_does` compares the table with `Color::blend` both ways:
  each mode with a factor is reached by it, and each without one is drawn by one source or reached by none.
- `a_layer_under_a_mode_drawn_in_place_copies_nothing` holds which modes of an image and a layer take a copy, and
  `a_clip_through_a_pixel_mixes_what_an_image_leaves_with_what_was_there` their pixels on the edge of a clip.
- `coverage_class_names_the_destination_factor_blend_state_for_uses` holds the classes against the states of one source.
- `a_draw_mixed_apart_takes_no_neighbour_into_passes_of_its_own`, `the_triangles_of_a_mesh_blend_one_after_another`,
  `a_stroke_that_crosses_itself_blends_once`, `copies_of_a_shape_mixed_apart_are_an_operation_each`,
  `a_recording_spliced_after_another_prefix_equals_one_recorded_there`,
  `edge_rects_give_the_pixels_of_a_whole_target_pass`,
  `screen_over_a_highlight_keeps_what_is_above_one` and `screen_of_two_highlights_is_white` hold §3, §4 and the
  Consequences; the tests of the targets above hold the rest.
- Measured on Windows 11, Direct3D 12, 1920x1080, in microseconds of the graphics processor a frame: the median of six
  processes on the RTX 3070 Ti, the fastest on the UHD 770, where a short run varies by up to two times.

  | Scene | RTX: before, after | UHD: before, after | Passes: before, after |
  |---|---|---|---|
  | 24 boxes, `Screen` | 571, 52 | 4895, 1004 | 49, 1 |
  | 24 boxes, `Multiply` | 563, 66 | 4750, 1506 | 49, 1 |
  | 24 gradients, `SrcAtop` | 96, 96 | 2518, 2245 | 1, 1 |
  | 24 paths, `SrcAtop` | 234, 79 | 2542, 1817 | 24, 1 |
  | 192 rows, `Screen` | 5097, 64 | 27197, 2091 | 576, 1 |
  | 8 sheets of the whole window, `SrcAtop` | 772, 140 | 12981, 2946 | 8, 1 |
  | 8 sheets, `Screen` | 932, 140 | 16610, 2945 | 17, 1 |
  | 8 sheets, `Multiply` | 920, 263 | 16691, 8237 | 17, 1 |
  | 24 images, `Multiply` | 474, 59 | 6432, 1896 | 49, 1 |
  | 24 images in a rounded clip each, `Multiply` | 483, 63 | 6653, 2138 | 49, 1 |
  | 192 icons, `Multiply` | 3299, 35 | 15733, 1326 | 385, 1 |
  | 24 layers, `Multiply` | 460, 389 | 5259, 5982 | 49, 49 |

  A sheet under `Screen` costs 0.53 and 0.56 times one under `SrcOver` (265 and 5259), which the shader of rounded boxes
  draws. Two blend sources cost a sheet 1.9 times what one does on the RTX and 2.8 times on the UHD. By option 3 the sheets
  under `Screen` took 264 and 8196, and the gradients under `SrcAtop` 2732 on the UHD where they had taken 1832 in the same run.

## Pros and cons of the options

### 1. Keep the copy

- Good, because one shader holds all fifteen modes.
- Bad, because each draw costs two passes and a copy of what is under it. Impeller draws every mode after `Modulate` so
  (`entity.h:28`) on a device without a framebuffer fetch.

### 2. Fixed blend states of one source

- Good, because every device has them.
- Bad, because `Multiply` has none. Skia stops here: `Screen` is its last coefficient mode (`SkBlendMode.h:71`), and
  `Multiply` reads the destination.
- Bad, because seven of the Porter-Duff modes draw a partial coverage through the portable compositor by such a state.

### 3. Every mode by its source factor

- Good, because the weight of the destination is any function of the source, a channel at a time, which is what `Screen`
  and `Multiply` need.
- Good, because four pipelines draw sixteen modes.
- Bad, because two sources cost a pixel up to three times what one does: a gradient under `SrcAtop`, which one source drew
  before, became dearer by half on an integrated card.

### 4. A state of one source for the frequent modes

- Good, because each mode an interface draws often is drawn by the cheapest state that is exact.
- Good, because the rare ones cost no pipeline.
- Bad, because which modes are frequent is a judgement. A pipeline of its own for each mode one source draws exactly would
  be eleven a sample count.

### 5. Two draws for `Multiply`

- Good, because it needs no second source: `d * (1 - (sa - s))` with the alpha masked, then `s * (1 - da)` added.
- Bad, because two overlapping shapes of one call would mix their first and second draws, so each shape is two calls,
  and the first result is rounded to the target's eight bits before the second.

### 6. Read the destination in the shader

- Good, because it draws every mode in place. Impeller does so where it can (`content_context.cc:768,1448-1472`).
- Bad, because `wgpu` gives no framebuffer fetch, and desktop cards under Direct3D 12 have none.

## More information

- An opaque destination turns `Multiply` and `HardLight` into weights with the source factor `1`
  (`da = 1` takes `s*(1 - da)` away), so one pipeline could draw them on every target known to be opaque. The engine does
  not track that a target is opaque; it is not chosen here.
