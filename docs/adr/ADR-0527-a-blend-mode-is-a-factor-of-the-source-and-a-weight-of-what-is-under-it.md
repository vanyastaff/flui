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
the pixels under it copied, and was mixed with them in a shader (`DrawItem::AdvancedShape`): two passes and a copy a draw.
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
| Passes a page of shapes of one kind takes under a mode drawn in place: a rectangle, a rounded or turned one, a path, a gradient | 1, with no copy or texture, and of one sample where the shape's coverage reaches the blender (§4) | `a_shape_under_a_mode_drawn_in_place_shares_the_pass_of_its_neighbours` |
| Pipelines for those modes of a shape and of each gradient kind, a sample count, on a device with two blend sources | 4 (8 for fourteen modes before) | `a_two_source_device_draws_every_mode_with_four_pipelines` |
| Ten operations of every kind and mode at random over each other, on a device with two sources and on one with one | what `Color::blend` gives one after another, within six levels of 255: half a level an operation, and one more | `operations_of_every_mode_in_any_order_leave_what_color_blend_does` |
| Pixels at coverage 0, a fringe and 1, translucent source and destination, on both devices | within 2 of 255 levels | `coverage_blend_reads_back_as_specified`, `gradients_read_back_as_specified` |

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
4. Two draws of one source for `Multiply`: the first weighs the destination, the second adds the source.
5. Read the destination in the fragment stage, as Impeller does where the device has a framebuffer fetch.

## Decision

Chosen: option 3, with option 2's state for `Screen` where the draw has one source.

### §1. A mode with a source factor is drawn in place

`SourceFactor::of(mode)` is exhaustive over `BlendMode`:

| `SourceFactor` | Modes, with the weight of the destination |
|---|---|
| `One` | `Clear` 0, `Src` 0, `Dst` 1, `SrcOver` `1 - sa`, `DstIn` `sa`, `DstOut` `1 - sa`, `Plus` 1, `Modulate` `s`, `Screen` `1 - s` |
| `DestinationAlpha` | `SrcIn` 0, `SrcAtop` `1 - sa` |
| `OneMinusDestinationAlpha` | `DstOver` 1, `SrcOut` 0, `DstAtop` `sa`, `Xor` `1 - sa`, `Multiply` `1 - sa + s` |

The source term is `s`, or nothing for `Clear`, `Dst`, `DstIn`, `DstOut` and `Modulate`. A weight reads the source alone and
lies between 0 and 1: an 8-bit target clamps what the fragment stage hands the blender. `Overlay`, `Darken`, `Lighten`, the
dodge, burn and light modes, `Difference` and the four of hue, saturation, colour and luminosity take a minimum, a branch or a
quotient of the destination, and keep the copy. So does `Exclusion`: by the factor `One` its weight is `1 - 2*s`, below
nothing for a bright source, and the factor `1 - d`, by which it is `1 - s`, would be a pipeline of every kind and sample
count for one rare mode.

### §2. Two blend sources: a pipeline for each source factor

On a device with `wgpu::Features::DUAL_SOURCE_BLENDING` the blend state is the source factor, `Src1` and `Add`
(`weighted_blend_state`). For source term `S` and weight `W` at coverage `c` the fragment stage gives

- `src0 = c * S`
- `src1 = (1 - c) + c * W`

which is `mix(d, factor * S + d * W, c)`. A shape, a gradient and a path in tiles take `BlendKey::Weighted(factor)`, and
their draws carry the mode (`weighted_mode_number`): a path's batch in its clip uniform, a gradient in its instance flags,
where gradients of different modes and one factor share a call. `SrcOver` keeps its own pipeline of one source, which nearly
every frame draws.

`Plus` under a partial coverage of its own or of its clip keeps the portable compositor on every device: no factor undoes its
clamp.

### §3. One blend source: a state a mode, and the portable compositor for coverage

`blend_state_for` gives `Screen` `(One, OneMinusSrc)`, alpha as `SrcOver`. It is linear in the source, so coverage folds into
it exactly: `BlendMode::coverage_class` answers `Absorbing`, and every path that draws such a mode draws it by this state on
every device: images, layers, fills by an image or a program, paths in tiles.

`Multiply` has no state of one source, so it stays `Advanced`: an image, a layer and a fill by a shader under it keep the copy
on every device, and a shape and a gradient on a device with one source.

The portable compositor takes only the eight modes whose coverage does not fold.

### §4. A shape under a mode drawn in place ends nothing

A draw under such a mode is recorded in the open segment, in the order it was made: no run joins an earlier one past a draw of
another mode than `SrcOver` that it meets (ADR-0510). Its edges decide what pass it asks for:

- A rectangle on whole pixels is two triangles whose sides lie on the sides of pixels (`TessEdges::OnPixels`), which one
  sample draws as four do. A rectangle between pixels is drawn as its path.
- A path is drawn as tiles (ADR-0512) under every mode whose coverage reaches the blender exactly: with two sources each mode
  of §1 but `Plus`, with one the `Absorbing` class (`PipelineKey::for_tiles`).
- The draws of a run are alike in how their edges reach the blender (`EdgeBlend`), so the passes a draw takes to keep its
  coverage apart are its own, and its neighbours stay in the segment's.
- Two operations that may be mixed apart are never one draw: together they would be mixed once where both lie.

### Consequences

- Good, because a `Screen` or `Multiply` shape draws in the pass of its neighbours: no copy, no texture, no pass.
- Good, because a shape and each gradient kind take four blended pipelines a sample count where they took eight, and draw two
  modes more with them.
- Good, because `Screen` draws into a target that is only a view, which no copy could be taken of, and the damage of a chunk
  that draws it is its own: it reads nothing outside it.
- Good, because a path under `Multiply` or a Porter-Duff mode is covered by area at one sample on a device with two sources.
- Bad, because `DstOver`, `SrcIn`, `SrcOut`, `SrcAtop`, `DstAtop` and `Xor` run a fragment stage that chooses by the
  mode, and a blender with two sources.
- Bad, because an image under `Multiply` keeps the copy until the image shaders have the second source.
- Bad, because a device with one source builds 35 pipelines a format more, those of `Screen`.
- Neutral, because the triangles of one mesh that lie over each other blend one after another under `Screen` and `Multiply`,
  as they do under `Plus` and in Skia; drawn apart they were laid over each other first, which a device with one source
  still does under `Multiply`.
- Neutral, because a float target clamps nothing: `Screen` of a source up to 1.0 over a brighter destination keeps the part
  above 1.0, which the shader cut, and a transparent source leaves a highlight as it was.

### Confirmation

- `SourceFactor::of` is an exhaustive match: a new mode does not compile until it is sorted, and
  `a_mode_has_a_source_factor_where_its_weight_reads_no_destination` compares the table with `Color::blend` both ways: each
  mode with a factor is reached by it, and each without one by none.
- `coverage_class_names_the_destination_factor_blend_state_for_uses` holds the classes against the states of one source.
- `a_draw_mixed_apart_takes_no_neighbour_into_passes_of_its_own`, `the_triangles_of_a_mesh_blend_one_after_another`,
  `a_stroke_that_crosses_itself_blends_once`, `copies_of_a_shape_mixed_apart_are_an_operation_each` and
  `screen_over_a_highlight_keeps_what_is_above_one` hold §4 and the
  Consequences; the tests of the targets above hold the rest.

## Pros and cons of the options

### 1. Keep the copy

- Good, because one shader holds all fifteen modes.
- Bad, because each draw costs two passes and a copy of what is under it. Impeller draws every mode after `Modulate` so
  (`entity.h:28`) on a device without a framebuffer fetch.

### 2. Fixed blend states of one source

- Good, because every device has them.
- Bad, because `Multiply` has none. Skia stops here: `Screen` is its last coefficient mode (`SkBlendMode.h:71`), and
  `Multiply` reads the destination.

### 3. Sorted by the source factor

- Good, because the weight of the destination is any function of the source, a channel at a time, which is what `Screen`
  and `Multiply` need.
- Good, because it takes pipelines away.
- Bad, because the shader chooses the weight by a branch, and only a device with two blend sources can use it.

### 4. Two draws for `Multiply`

- Good, because it needs no second source: `d * (1 - (sa - s))` with the alpha masked, then `s * (1 - da)` added.
- Bad, because two overlapping shapes of one call would mix their first and second draws, so each shape is two calls,
  and the first result is rounded to the target's eight bits before the second.

### 5. Read the destination in the shader

- Good, because it draws every mode in place. Impeller does so where it can (`content_context.cc:768,1448-1472`).
- Bad, because `wgpu` gives no framebuffer fetch, and desktop cards under Direct3D 12 have none.

## More information

- An opaque destination turns `Multiply` and `HardLight` into weights with the source factor `One`
  (`da = 1` takes `s*(1 - da)` away), so one pipeline could draw them on every target known to be opaque. The engine does
  not track that a target is opaque; it is not chosen here.
