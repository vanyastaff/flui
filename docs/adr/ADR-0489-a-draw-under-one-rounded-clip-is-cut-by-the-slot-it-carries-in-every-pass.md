# ADR-0489: A draw under one rounded clip is cut by the slot it carries, in every pass

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) §3 for the lattice
  as the coverage of a draw, or of a group's composite, under one leaf only
- **Supersedes:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3 for which clipped runs the early-Z pass admits only
- **Superseded-by:** [ADR-0499](ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md)
  §5 for a shape a mask once could not hold, which took its slot near or not, and for the slot of a
  draw under a mask, only
- **Related:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md) (the draws that
  isolate their coverage)
- **Revised:** 2026-12-23: the coverage a slot gives, the coordinates it holds and which chains take a
  mask, rewritten for a shader that takes the shape once a pixel in place of four times; and which
  rectangles a scissor and a slot hold, and the form of a group's composite, which read a mask for
  every clip
- **Revised:** 2026-12-24: a shadow and the fills of ADR-0524 read a slot, where each took a mask; a
  draw its clip holds whole names no slot, a pixel in the middle of a clip asks for no shape, and a
  table holds 160 clips in place of 64.
- **Revised:** 2026-12-25: a run's form is its chain's in every attachment. The case of an attachment
  mapped to the root by more than its origin is gone with the mapping (ADR-0102 §3).
- **Revised:** 2026-12-28: a draw under several shapes names the one that cuts it, and a mask is cut
  of two such shapes only for a run in which both cut a draw. It was cut for every chain of two.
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
- A chain a slot does not hold keeps ADR-0102's membership: a draw two rounded clips cut,
  differences, paths.
- The answer costs a warm frame no memory and at most a walk of the chain where the clip changes.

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
| `Scissor` | rectangles that stand upright, a quarter turn and its rounding included, and leave each pixel whole, which the draw's scissor is: a hard one keeps the pixels whose centre it holds, wherever its edges stand, and an antialiased one has them all between two pixels (`held_pixels`) |
| `Slot` | the same, and one other intersecting shape that has a slot: a rounded rectangle or a superellipse (`ClipSlot::rrect`, `ClipSlot::rsuperellipse`), or a rectangle that is turned or ends inside a pixel, as one of square corners |
| `Mask` | every other |

The state stack holds the slot of the innermost shape a scissor is not, so a draw recorded under a
chain of the form `Slot` carries one, and one under a chain of the form `Mask` carries none
(`GpuStateStack::active_clip`).

A clip repeated over itself, a rounded card inside a `Material` of its shape, adds no link: being
inside a shape twice is being inside it once, so the chain keeps its form (`ClipLink::is_repeated_by`).

**The form of a run** (`run_clip`, `replay/flush/run_clip.rs`) is what is left of its chain's, and `Mask` where
the run's pass cannot read it: a run that isolates its coverage (ADR-0103), which mixes by the mask, but
for the fills of images and programs, which fold the slot into the coverage they write
([ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md) §3).
Scissors and slots are in the pixels of the target their draws are recorded for, and an attachment
is a cut of it (ADR-0102 §3). The early-Z pass, the
ordered pass, its passes of four samples and the runs between coverage operations all ask this
function. Only runs of the form `Mask` resolve one, over the pixels those runs write.

**A draw that its clip holds whole is not cut.** Most draws under a rounded clip lie inside it, the
rows of a card and the text of a dialog, and a slot would have each of their pixels ask for a shape
that cuts none. A rounded box is convex, so it holds a box of pixels whose four corners it holds
(`ClipSlot::holds`). Once a frame is recorded, each run under a slot is asked this of the pixels it
reaches, which the order of runs measures in any case (ADR-0510). In a run the edge meets, each
rectangle, circle, arc, shadow and image is asked by itself (`DrawSegment::name_what_cuts`); a run of
gradients, paths, fills or letters keeps its slot whole.
A draw that is held names no slot. A run of them is of the form `Scissor`, so one that isolates its
coverage takes no mask, an opaque fill hides what lies under it in the early-Z pass, and a shadow or
a gradient may be drawn in that pass. A group that the shape holds is composited the same way, and an
opacity group whose disjoint draws it holds needs no target (`try_elide_opacity_segment`,
[ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).

**A draw under several shapes is cut by the one that does not hold it.** A card in a dialog, or a
picture in a card, stands under two rounded clips and mostly meets the edge of the inner alone. A chain
is of the form `Mask` as it is recorded, and where each of its links is a rectangle a scissor holds or
an intersecting shape with a slot (`ClipChain::shapes`), its runs are asked of each shape in the same
way (`what_cuts`). A draw cut by one names that one, and draws of one run may name different ones, since
each names its own entry of the table. A run of gradients, paths, fills or letters is asked by its one
box, which two shapes may cut where neither cuts the same draw. `RecordedRun::form` says what is left of
the chain: `Scissor`, `Slot`, or `Mask` where two shapes cut a draw or such a box, where the table is
full, and under a path, a difference or a shape without a slot. A chain with a clip that a motion track
moves keeps its form: what cuts a draw changes between ticks, whose damage is the sides that move
([ADR-0530](ADR-0530-a-tick-redraws-where-its-tracks-stood-and-where-they-stand.md)).

**The form of a group's composite** (`GpuReplay::composite_group_texture`, `replay/composite.rs`) is
the chain it owns (ADR-0102 §4), asked the same way. The composite is one quad, so it is cut to the
whole pixels the chain can leave a part of (`ClipChain::root_pixels`), which is all a chain of the
form `Scissor` needs, and under one of the form `Slot` it names the slot in a clip table of its own.
A composite that reads its destination, as an advanced blend does and as `Clear`, `Src` and `DstIn`
do under an antialiased clip, takes the mask, which its shader mixes by. Layers of an opacity, a
blend or a filter, backdrop filters, path shadows and 3D scenes composite through this one function.

**The slot** (`ClipSlot`, `record/clip_slot.rs`, `shaders/include/clip_shape.wgsl`) holds the box of
the shape in pixels along the shape's own two axes, worked out once a clip in `f64`: the coordinate
of each side, the radii of each corner, and how both coordinates change by a pixel of the screen. A
fragment then finds its place by two dot products, with no inverse and no derivative, and a side in
view is held to a thousandth of a pixel however large the shape is and however far its centre.

Of the two sides of a hard slot along an axis one holds the centres that lie on it and the other does
not: a centre belongs to the shape right of a side, and below a level one, as a scissor and a mask
have it (`hard_sides`). The slot says which by the `f32` it names, the side's own or the next one
inward, so the shader compares both the same way, in a corner as beside one. It asks at the pixel's
centre itself, not at the interpolated position, which is a few `f32` off. Two hard clips of one
transform that share a side then share no pixel and leave none out, at any angle and in any place of
a target. Along the screen's axes the answer is a scissor's and a mask's to the last bit. Along
others a coordinate is an `f32` product, and a mask beside the slot may give a centre within that
rounding of the side, some ten thousandths of a pixel, to the other shape.

**The middle** of a slot is a box in which its shape covers each pixel whole (`ClipSlot::middle`): the
largest of the box that reaches under the curve of each corner and the two that pass between the
corners. A card of 300 by 240 with corners of 16 has 91 % of itself there, a circle of 96 across 59 %. The vertex
stage places each corner of a draw from the middle of its clip (`placeInClip`), and a pixel whose interpolated place is in
the middle is whole after two comparisons: it reads nothing of the table and asks for no shape. The box
stands half a pixel further in than the pixels a side can reach, which is more than a place is off by.

An instance names its entry of the table in a lane of its own, a shadow in the bits of its first flag word
above the eighth (`SHADOW_CLIP_SHIFT`), so that it stays 128 bytes; a tessellated batch and a fill of an
image or a program hold the slot in their uniform.

**Coverage** (`clipShapeCoverage`, `shaders/include/clip.wgsl`) runs at the pixels of a clipped draw that are
not in the middle, which on a small card or a thin band is most of them, so its cost is fill rate and it
takes the shape once a pixel:

- Beside the corners a pixel is whole after one comparison, or is cut by the nearest side along each
  axis. One line leaves a trapezoid or a triangle of a pixel (`cutByLine`), exact at every angle.
- In a corner the pixel is cut by the tangent nearest it, less the sliver between the tangent and
  the curve, which the curve's bend and the length of the cut give.
- A corner that bends to under 0.57 of a pixel, 1.05 for a superellipse, is nearer a square one than
  its tangent, so its slot holds it square and the box as much smaller as the corners leave out. So
  a circular corner keeps its slot at any uniform scale, and a card of them that shrinks to nothing
  never changes what cuts it. An elliptical corner does, and one in a skew: their ends bend to less
  than that while the corner is still longer than a pixel.
- The corners are parted along one axis, and the two of each side along the other, where the radii of
  a side always fit. The first axis is the one along which the corners do not reach past each other.

How far each is from the area at worst, in levels of 255, over 24 000 places and turns a row for the
slot, against a mask's 64 samples:

| Edge | Slot | Mask |
|---|---|---|
| a straight side | 1 | 16 |
| a square corner | 7 | 14 |
| a corner of radius 1, 2, 4 and 9 | 17, 8, 4, 3 | 14 |
| a corner of radius 0.3 to 0.6, about the change to a square one | 31 | 14 |
| a superellipse's corner of radius 0.5, 1, 2 and 9 | 11, 24, 13, 3 | 14 |
| a corner of radius 4 stretched 5 times, or skewed by 1 | 18, 10 | 16, 20 |
| a band 0.1 to 1.5 pixels wide | 21 | 26 |
| a pill 0.3 to 2 pixels wide | 27 | 20 |
| a circle 0.1 to 3 pixels across | 26 | 9 |

The slot is the farther at corners of a pixel or less, where a card is a few pixels across or is on
its way to nothing. There the difference is one pixel's shade, and a mask costs a pass a clip: a
list zoomed out would pay it for every card at once. So a round corner of any size keeps its slot.

Three shapes have no slot and take a mask, since there a slot is far from the area and not only from
the samples (`ClipSlot::placed`):

- **A corner far longer than wide**, whose end bends to under that least bend: a radius of 8 by 2,
  or a card turned nearly edge on.
- **A square corner whose sides lean** to within 78 degrees of each other: the area two such sides
  leave of a pixel is not the product of what each leaves.
- **Opposite corners that reach past each other** on both axes, so that no line parts the four
  corners.

Nor has a shape without area, or one over 2^62 across, whose squares no `f32` holds.

Taking the area of a pixel in four quarters, each by its nearest side, is within 12 levels at every
corner. It takes a full-screen gradient 1.5 times as long on an integrated GPU (Intel UHD 770), under
a clip or under none, since the shader holds the code. One tangent without the sliver is 20 levels
off at a radius of 1, and a linear ramp one pixel wide up to 11 off a side at 45 degrees.

### Consequences

- Good, because a frame of rounded pictures, avatars, gradients and paths resolves no mask, in a
  list or out of it.
- Good, because a rounded card inside a list's viewport takes the early-Z pass.
- Good, because a clip costs a GPU its edge and little more. At 1920 by 1080 on Direct3D 12, in
  microseconds of the GPU, against a slot asked at every pixel and the same draws under no clip:

  | Scene | Intel UHD 770 | under no clip | RTX 3070 Ti | under no clip |
  |---|---|---|---|---|
  | a page of cards in one rounded clip | 3506 → 590 | 480 | 172 → 79 | 75 |
  | 24 shadows, each in a card | 2312 → 1299 | 1300 | 109 → 78 | 78 |
  | 24 cards of text, each a clip | 1835 → 1181 | 463 | 109 → 101 | 72 |
  | 192 round pictures | 1931 → 1713 | 1281 | 102 → 89 | 68 |
- Bad, because two draws under one clip can stand a sample's step apart on its edge when one of
  them reads the mask: a draw with a blend that isolates its coverage.
- Bad, because a run under several shapes takes its mask for one draw both cut. Where such a draw comes
  or goes, the others of its run change on the edge by a sample's step, which a partial frame shows only
  where it draws.
- Bad, because a fill still feathers by a smoothstep (`sdfToAlpha`), so it stands up to a tenth of a
  pixel's coverage from a clip to its own shape, as it stood from the mask.
- Bad, because the composite of a group that reads its destination, for its blend or for the sake of
  its coverage, still takes a mask under a slot's shape, and so does a backdrop turned under another
  clip that cuts it, as its own box is a second shape.
- Bad, because a pixel is handed two numbers more, under no clip too, which 192 pictures pay with 2 to 3 %
  of their GPU time.
- Bad, because a draw of a run its clip cuts is asked by itself, and a longer table is searched for
  longer: a frame of 1200 boxes under one clip takes the processor 4 % more instructions, and one of 192
  clips 8 %.
- Neutral, because a pixel of a corner still asks for the shape, and so does each beside a side. 24
  shadowed cards that reach the edge of their clip take the UHD 770 what they took with a mask a card,
  within 2 %, and the RTX 3070 Ti 5 to 8 % less.

### Confirmation

- `a_draw_of_any_kind_is_cut_at_the_contour_of_a_rounded_clip`
  (`crates/flui-engine/src/painter/tests/rounded_clip.rs`) reads back eleven kinds of draws, a group
  and a backdrop among them, under six clips, at rest, turned and in a zoom, against their contours,
  and counts the masks. `clip_layers_read_back_as_the_clip_contract_specifies`
  (`src/tests/clip_layer_readback.rs`) holds a group in a group under one slot, and the blends that
  read their destination.
- `a_rounded_clip_cuts_a_shadow_as_its_mask_does` (`painter/tests/rounded_clip.rs`) compares seven kinds of
  shadows cut by the slot with the same cut by a mask, and
  `a_fill_is_cut_by_a_slot_as_by_a_mask` (`src/tests/shader_fill_readback.rs`) the fills of ADR-0524.
- `a_chain_is_cut_by_what_its_draws_carry` (`crates/flui-engine/src/record/state_stack.rs`) holds
  the table above, in every order of links, and that a draw under `Slot` carries one;
  `a_rounded_clip_installs_the_slot_of_its_shape` holds which shapes have a slot.
- `a_slot_gives_a_pixel_the_area_a_side_leaves_of_it`,
  `a_slot_is_near_the_area_of_its_shape_at_a_corner` and
  `a_rounded_clip_thinner_than_a_pixel_leaves_its_area` (`painter/tests/rounded_clip.rs`) compare
  the coverage with the area: along a side at seven angles and scales, at corners of each kind in
  the table and at two squeezed to a pixel, and at widths under a pixel.
  `a_rounded_clip_of_any_size_cuts_where_its_corners_are` holds a card of 1.2 million pixels, one
  zoomed to twenty million and one that grows from nothing, and
  `a_rounded_clip_squeezed_to_a_line_leaves_nothing_beside_it` one turned to its edge.
  `a_rounded_clip_far_from_the_origin_cuts_where_it_stands` compares a clip at 10^6, 10^7 and 10^9
  pixels with the same one near the origin.
  `coverage_blend_reads_back_as_specified` blends through the slot and through a mask to one value.
- `a_draw_its_clip_holds_looks_as_one_that_asks_for_the_clip` (`painter/tests/held_draws.rs`) compares
  random frames whose held draws name no slot with the same where each names one, and
  `a_shape_holds_a_box_it_covers_whole_and_no_other` and
  `the_middle_of_a_shape_holds_whole_pixels_and_most_of_it` (`src/record/clip_slot.rs`) compare the two
  answers with the shape itself, turned, leant and squeezed.
- `a_draw_its_clip_holds_takes_the_work_of_one_under_no_clip` (`painter/tests/held_draws.rs`) compares
  the passes, pipelines, groups and draws of each kind of draw with those of the same draw under no clip.
- `a_large_unclipped_fill_beside_a_clipped_one_takes_the_pipeline_without_a_clip` counts the pipelines
  of the ordered and the early-Z pass
  ([ADR-0510](ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md) §4).
- `draws_under_nested_rounded_clips_look_as_through_a_mask` compares 60 frames of every kind of draw under
  two and three shapes with the same frames through masks; `a_draw_names_the_one_of_two_shapes_that_cuts_it`
  reads the names, and `rounded_cards_in_a_rounded_dialog_take_no_mask` counts the masks of such a page
  (`painter/tests/held_draws.rs`).
- `RunOrder::name_what_cuts` asserts in debug builds that each draw recorded under a chain of the
  form `Slot` carries one (`DrawSegment::draws_carry_a_slot`) before the held ones lose theirs, so every
  readback of the engine checks it.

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
- Bad, because a draw has one slot, so one that two shapes cut still takes a mask.

## More information

A second slot a draw would hold a draw that two rounded shapes cut: a rounded picture that touches the
corner of a rounded card. It would cost its bytes in every instance, and such a draw is one of a page:
of 24 rounded cards in a rounded dialog, drawn on a software rasterizer, one keeps its mask. There the
page went from 24 masks and 73 calls to 1 and 5, and from 1.6 to 0.4 ms of the processor.
