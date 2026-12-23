# ADR-0489: A draw under one rounded clip is cut by the slot it carries, in every pass

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) §3 for the lattice
  as the coverage of a draw under one rounded leaf only
- **Supersedes:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3 for which clipped runs the early-Z pass admits only
- **Related:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md) (the draws that
  isolate their coverage)
- **Sources:** `google/skia@0442877 src/gpu/graphite/ClipStack.cpp:1758`
  (`ClipStack::visitClipStackForDraw`: one rectangle or circular rounded rectangle a draw is
  evaluated in its shader, and an atlas mask holds the rest); `servo/webrender@e1c924e
  webrender/src/clip.rs:1555` (`needs_mask`: a rectangle aligned with the primitive is part of
  it, and a rounded one always takes a mask task)

## Context and problem statement

A draw recorded under a rounded clip carries that clip in its slot: an instance names it in the
segment's clip table, a path batch holds it as a uniform. The shaders of rectangles, circles,
arcs, glyphs, gradients, images and paths all evaluate it. The early-Z pass draws by it
(ADR-0427 §3), but only rectangles and glyphs. The ordered pass, which draws every image, every
path and most gradients, ignores it and resolves a coverage mask for each clip: a texture, a
render pass and a bind group a clip, and a texture read a fragment. A page of round avatars and
rounded pictures is the common case, so 24 avatars cost 24 passes before the first is drawn, and
on a tiling GPU each pass loads and stores its target.

A list adds a rectangle to each chain, the viewport's. The early-Z pass took no such chain, so a
rounded card inside a list lost its early-Z too.

Which draws can their slot cut, and in which passes?

## Decision drivers

- One rounded clip, alone or in a viewport, costs no pass, no texture and no binding.
- A draw is cut at the shape's contour whichever route it takes, and by nothing its chain does
  not hold.
- A chain a slot does not hold keeps ADR-0102's membership: nested rounded clips, differences,
  paths.
- The answer costs a warm frame nothing that grows with the chain.

## Considered options

1. The mask for every rounded clip outside early-Z.
2. A mask atlas kept across frames, as Graphite's for clips it cannot evaluate.
3. A stencil or a four-sample target written with the clip's shape.
4. The slot, wherever the chain is one rounded shape among rectangles the scissor holds.

## Decision

Chosen option: 4. The slot is on the draw already, so it removes work and adds none.

**The form of a chain** (`ClipForm`, `record/clip_chain.rs`) says what cuts a draw as its chain
does. A link tells its own form where it is recorded and joins it to the form of the chain it
extends, so a chain answers from its last link:

| Form | Chain |
|---|---|
| `Unclipped` | no link |
| `Scissor` | hard upright rectangles on whole root pixels, which the draw's scissor is |
| `Slot` | the same, and one intersecting rounded rectangle or superellipse whose slot is the shape (`clip_geometry::rrect_slot`, `rsuperellipse_slot`), under a transform that inverts (`ClipSlotLayout::mapped`) and where the slot is as near the shape as a mask (`is_as_near_as_a_mask`) or no mask holds it |
| `Mask` | every other |

The state stack installs the slot of every rounded shape that has one and a mapping, so a draw
recorded under a chain of the form `Slot` carries one.

A clip repeated over itself, a rounded card inside a `Material` of its shape, adds no link: being
inside a shape twice is being inside it once, so the chain keeps its form (`ClipLink::is_repeated_by`).

**The form of a run** (`run_clip`, `replay/flush/run_clip.rs`) is its chain's, and `Mask` where
the run's pass cannot read it: a shadow, whose instances have no slot; a run that isolates its
coverage (ADR-0103), which mixes by the mask; and a segment whose attachment maps to the root by
more than the identity, which ADR-0102 §3 allows and no recording makes yet, since scissors and
slots are in root pixels. The early-Z pass, the ordered pass, its passes
of four samples and the runs between coverage operations all ask this function. Only runs of the
form `Mask` resolve one, over the pixels those runs write.

**Coverage.** A slot gives a pixel the area its shape covers of it (`clipShapeArea`,
`shaders/include/clip.wgsl`), and a mask counts 64 samples of the same area. A pixel inside the box
and level with no corner is whole without a distance, as most of a card's are; one whose distance
is past its own reach is whole or empty. A pixel on the edge is taken in four quarters: each gets
the area the nearest side leaves of it (`edgeArea`), exact for a straight side at every angle, and
no more than the four sides of the box leave together, which is what a square corner and a band
thinner than a pixel have. How far each is from the area at worst, in levels of 255, turned by 0 to
45 degrees at four places, against 700 points of a low-discrepancy sequence a pixel:

| Edge | Slot | One side a pixel | Mask |
|---|---|---|---|
| a straight side | 1 | 1 | 16 |
| a square corner | 2 | 6 | 14 |
| a corner of radius 0.5, 1, 2 and 4 pixels and up | 8, 5, 4, 3 | 20, 22, 13, 8 | 14 |
| a superellipse's corner of radius 0.5 to 9 | 8 | 28 | 14 |
| a corner of radius 2 or 4 stretched 5 to 8 times | 9 | 33 | 16 |
| a corner skewed by 1 | 12 | 51 | 20 |
| a band 0.1 to 1.5 pixels wide | 7 | 14 | 26 |
| a pill 0.3 to 1.5 pixels wide | 15 | 28 | 20 |
| a circle 0.1 to 3 pixels across | 19 | 54 | 9 |

One side a pixel is what a distance field gives in one evaluation, and it would leave small,
skewed and stretched corners to a mask.

The slot is the farther in three places, and there the chain takes a mask:

- **A corner squeezed sharp.** The nearest side is found in the shape's space, and under a mapping
  that squeezes one axis over twice as much as the other, or leans them past 60 degrees, it is
  another one than the nearest on the screen. Where the corner then bends to under a fifth of a
  pixel, a card turned edge on, the slot is up to 90 levels off and a mask up to 30.
- **Sides that lean to within 41 degrees of each other**, a skew by more than 1.1: the area two
  such sides leave of a pixel is not the product of what each leaves, and the slot is up to 65
  levels off.
- **A shape over 2^21 pixels across.** A slot holds its shape about the shape's own centre in
  `f32`, which steps by a sixteenth of a pixel at the ends of such a shape and by more past it. A
  mask of a small shape zoomed that far holds its corner near the origin exactly.

Over 14 000 random affine maps of rounded rectangles and superellipses the slots this rule leaves
are 22 levels off at worst.

A mask holds no coordinate past `GPU_CLIP_LIMIT` (2^20) and refuses the frame, which a card that
grows from nothing far from its origin reaches in its first frames, so a shape no mask holds is
left to its slot, near or not, up to 2^62 across, whose squares an `f32` holds
(`ClipSlotLayout::try_new`).

A linear ramp one pixel wide across the distance is up to 11 levels off a side at 45 degrees, and
the smoothstep of the fills up to 24 off an upright one.

The mapping to a slot is taken in `f64`, so a canvas drawn in coordinates far from the origin is
cut where it stands. A path made as a rounded shape is read as one only where a mask could hold it
too (`clip_chain::node_holds`), since past that its contour is what a mask refuses.

### Consequences

- Good, because a frame of rounded pictures, avatars, gradients and paths resolves no mask, in a
  list or out of it.
- Good, because a rounded card inside a list's viewport takes the early-Z pass.
- Bad, because two draws under one clip can stand a sample's step apart on its edge when one of
  them reads the mask: a shadow, or a draw with a blend that isolates its coverage.
- Bad, because a fill still feathers by a smoothstep (`sdfToAlpha`), so it stands up to a tenth of a
  pixel's coverage from a clip to its own shape, as it stood from the mask.
- Bad, because a fragment program and an image shader draw outside segments and still read a mask
  ([gaps](../gaps.md)).
- Bad, because a draw that reads a mask still refuses the frame where the mask does not hold its
  clip: a shadow, or one of two nested rounded clips, in a card that grows from under a thousandth
  of its size ([gaps](../gaps.md)).
- Neutral, because composites of a group (ADR-0102 §4) read the mask: a group's clip is its
  composite's, and there is one a group.

### Confirmation

- `a_draw_of_any_kind_is_cut_at_the_contour_of_a_rounded_clip`
  (`crates/flui-engine/src/painter/tests/rounded_clip.rs`) reads back nine kinds of draws under
  four clips, at rest and turned, against their contours, and counts the masks.
- `a_chain_is_cut_by_what_its_draws_carry` (`crates/flui-engine/src/record/state_stack.rs`) holds
  the table above, in every order of links, and that a draw under `Slot` carries one;
  `a_rounded_clip_installs_the_slot_that_is_its_shape` holds which shapes have a slot.
- `a_slot_gives_a_pixel_the_area_a_side_leaves_of_it`,
  `a_slot_is_near_the_area_of_its_shape_at_a_corner` and
  `a_rounded_clip_thinner_than_a_pixel_leaves_its_area` (`painter/tests/rounded_clip.rs`) compare
  the coverage with the area: along a side at seven angles and scales, at corners of each kind in
  the table and at two squeezed to a pixel, and at widths under a pixel.
  `a_rounded_clip_of_any_size_cuts_where_its_corners_are` holds a card of 1.2 million pixels, one
  zoomed to twenty million and one that grows from nothing.
  `a_rounded_clip_far_from_the_origin_cuts_where_it_stands` compares a clip at 10^6, 10^7 and 10^9
  pixels with the same one near the origin.
  `coverage_blend_reads_back_as_specified` blends through the slot and through a mask to one value.
- `run_clip` asserts in debug builds that each draw of a run it leaves to the slot carries one
  (`DrawSegment::draws_carry_a_slot`), so every readback of the engine checks it.

## Pros and cons of the options

### 1. The mask for every rounded clip outside early-Z

- Good, because one rule holds for every chain, and coverage is counted on the lattice.
- Bad, because each clip is a pass, a texture and a binding, and each fragment a texture read.

### 2. A mask atlas kept across frames

- Good, because a clip that stands still costs no pass.
- Bad, because a scrolled list moves its clips by fractions of a pixel, so its masks are resolved
  again, and every fragment still reads a texture.

### 3. A stencil or a four-sample target

- Good, because any path is a clip, at the cost of its triangles.
- Bad, because the coverage falls to four or eight levels, and each pass gains an attachment.

### 4. The slot

- Good, because the slot is on each draw already: it removes work and adds none.
- Good, because the coverage is the exact area a straight side leaves, with no sample to count.
- Bad, because a draw has one slot, so two nested rounded shapes still take a mask.

## More information

A second slot a draw would hold two nested rounded shapes. It is worth its bytes in every instance
once a measured page nests them: a rounded picture that touches the corner of a rounded card.
