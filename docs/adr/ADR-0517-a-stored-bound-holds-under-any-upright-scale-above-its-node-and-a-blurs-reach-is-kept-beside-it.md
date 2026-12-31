# ADR-0517: A stored bound holds under any upright scale above its node, and a blur's reach is kept beside it

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8 for its stored bounds only (two bounds for each node, one read where the chain above scales by
  less than 1)
- **Superseded-by:** [ADR-0545](ADR-0545-a-draws-blur-is-measured-in-its-own-space-and-the-map-carries-it-whole.md)
  for what is kept of a blur beside the bound: the map carries a blur with its box, so its reach is in the
  bound, a clip cuts it as any ink, and `Scope` has no `spread`
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §4 (what a stored bound is for, and how a patch refits it),
  [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (a chain takes each transform by what it makes of the plane),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) §3
  and [ADR-0539](ADR-0539-a-clip-hides-what-lies-more-than-a-unit-past-it-whatever-map-stands-above.md)
  (the paint walk's own rule for the same pixel)
- **Revised:** 2026-12-25: how far a turned pixel stands beside what a clip left is kept with the bound,
  in pixels, so a turn inside a content holds under a scale above it too, and a reader of the whole
  chain adds the same distance where it grew the box by a pixel's reach
- **Sources:** `webrender` 0.69.0 `src/visibility.rs` (`update_prim_visibility` resets every primitive
  each frame and builds its clip chain anew, `clip_store.build_clip_chain_instance`)

## Context and problem statement

A scene node stores what its subtree draws, in its own space (ADR-0304 §4). The cull reads the bound
to leave the node out of a partial frame, and a placement reads it for its damage. Two things a node
draws depend on the chain above it, which the node does not know:

- An anti-aliased clip shows, in a pixel its edge crosses, content that lies outside the clip and
  inside that pixel. How far apart the two may lie is how wide a pixel is in the node.
- The renderer blurs a shadow and a mask as wide on both axes of the surface as the chain stretches
  the longer one. How far that is along the other axis is how the chain scales the two.

| Fact | Evidence |
|---|---|
| The strip kept of a clip was measured with the scale above taken as 1, so under a scale of 0.5 content between one and two units short of the clip fell outside it: the cull dropped the node, and moving it left the pixel stale | `an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares`, `crates/flui-layer/tests/scene_damage.rs`, which pinned the miss before |
| A blur was grown in its own space and mapped after, so under a scale of `(1, 0.1)` the bound held a tenth of it along the second axis, where the renderer of the time drew all of it (since ADR-0545 it draws that tenth) | `a_blur_under_a_scale_of_the_axes_apart_is_scaled_with_its_box`, the same file |
| A turn inside a content grew the box under it by what a pixel no wider than a unit of the node reaches, so under a scale of 0.1 above it the cull left out a pixel six units from the corner | the first case of `a_pixel_that_shows_ink_through_a_clip_is_never_lost`, `crates/flui-layer/tests/clipped_ink.rs`, which fails without the distance |

What does a node keep, so that its bound holds whatever stands above it, and nothing is measured again
when that changes?

## Decision drivers

- A bound never under-reports, and what it over-reports is redrawn: a cull that enters a node for
  nothing costs a walk, a node left out costs a wrong pixel.
- A transform above a node changes on every frame of a zoom or a page transition. Nothing below it is
  folded again for that.
- A page holds thousands of nodes and scopes, each with its bound; a field added to one is added to all.
- A retained bound equals the one folded anew (ADR-0406), so it follows from the content alone.

## Considered options

1. One bound: of a clip that cut content away whole, the strip nearest to the content; beside the
   bound, how far a blur in it reaches and how far a turned pixel stands; and of a clip that cuts a
   blur, the whole clip.
2. Two bounds, one for a chain that scales by 1 or more and one that keeps such a clip whole, and the
   reader picks by the chain (ADR-0425 §8).
3. A strip measured at the least scale seen above the node, folded again when that falls.
4. No stored bound: every node's clip chain is built on every frame, as WebRender does for every
   primitive.

## Decision

Chosen option: 1, because a pixel that touches the clip and the content touches that strip at every
upright scale, so there is nothing to pick between.

- **The strip.** `Rect::shown_through` (`flui-foundation`) answers what of a clip box shows some ink:
  what the two share, or where they share no area a strip of the clip along the edge or in the corner
  nearest to the ink, one unit wide or as wide as the clip where that is narrower. On each axis a
  pixel that touches two intervals lies over all between them. Under a chain that keeps the sides of a
  rect upright the pixel therefore touches the edge of the clip between the two, however large the
  scale makes it. The width of the strip decides nothing; it gives the box an area.
- **A turn.** A pixel that a map turns touches the clip and the ink beside a corner of what is kept. It
  touches the one at a point and the other at a point, no more than itself apart, and on its way between
  the two it crosses the span of the kept box along each axis, though not both at once. Along an axis of
  the surface it therefore misses the mapped box by what one axis of the space gives and the other takes
  back. For a map `x' = a·x + c·y`, `y' = b·x + d·y` that is at most

  ```text
  (max(|a·c|, |b·d|) + past) / |a·d - b·c|   device pixels,
  past = min(|a·d|, |b·c|) where a·d and b·c have one sign, 0 elsewhere
  ```

  which holds no length of the space: half a pixel under a turn that scales both axes alike, at any
  scale. So a scope keeps that distance in pixels beside its box (`Scope::turned`), and a scale above the
  node says nothing of it. A map further out takes the distance as many times farther as it stretches one
  direction more than another (`‖M‖·‖M⁻¹‖` by the largest row sum: 1 for a scale alike, 2 at the most for
  a turn) and adds its own. A motion track that turns doubles it and adds half a pixel, which bounds
  every angle. The distance is rounded up to halves, so a node that turns on changes its box alone and
  its parent folds nothing. A clip keeps its strip under a turn as under any map, whether a layer of the
  same content, a display list or a child node holds it.
- **A clip in a motion.** A known chain is cut where a track is told from, and there two points of one
  pixel lie further apart than a pixel: a diagonal under a track that turns, times what the maps above it
  stretch one direction more than another, and three pixels under one that scales (`Sweep::spans`). The clip
  is taken as that much larger, or ink it shows in one pixel at another place of the motion is cut away.
- **The blur.** A scope carries, beside its box, how far its widest blur reaches in units of its space,
  the blur itself being in the box:

  ```rust
  // flui-layer, crate-private
  struct Scope {
      local: Reach,
      spread: f64,
      kernel: f64,
      turned: f64,
  }
  ```

  A map that scales the axes apart grows the mapped box along the axis it stretches less by the rest
  of the blur. A map that scales both alike reads nothing of it. The kernel of a filter stays apart
  from it: it is in device pixels, whatever the maps above.
- **A blur a clip cuts** keeps the whole clip in a stored bound, as a display list's extent does under
  its own clips. Neither a strip nor the part the two share says how much of the blur a map that turns
  and scales the axes apart brings into the clip: under `scale(1, 0.1)` over a turn of 45° a blur of
  31 units reaches 220 along each axis of the node.
- **A known chain.** A footprint of an entry and the cull of a chunk know the whole chain. The box is
  grown there to all its blur reaches along each axis of its space, which the map to the surface as a
  whole tells and no single step of it does (two turns that cancel out), and is then cut as sharp ink
  is, its blur spent: content whose ink and blur end further from a clip than a pixel is cut away. An
  effect whose update a patch composites over the same content is the exception: what it holds is
  folded once for both versions, as a stored bound is, and taken through each one's chain.

### Consequences

- Good, because a scale above a node changes nothing it keeps, at any scale.
- Good, because the strip is one unit wide where option 2 kept the whole clip.
- Bad, because the bound keeps a strip for content however far from the clip, and a whole clip for a
  blur or under a track that turns, so a cull can enter a node that shows nothing there, and a node that moves
  damages the clip it does not fill. A cull drops the chunk by the known chain.
- Good, because a turn adds half a pixel to a footprint, where the box grown by a pixel's reach before the
  turn added up to two.
- Bad, because every node, scope and block of siblings holds two `f64` more, the blur's and the turn's.
- Bad, because the distances of a chain are added step by step: two turns that lie in two nodes say a
  pixel and a half where the map of both says a half.
- Bad, because one length cannot say along which axis a blur was stretched: one that a scale of
  `(10, 1)` in the node stretched, and a scale of `(0.1, 1)` above it undoes, is bounded as ten times
  as wide as it is drawn. The bound over-reports for as long as the two stand.
- Neutral, because a child that begins or ends to blur, one whose blur draws in from the widest with no
  slot beside it as wide, or one under a map that scales the axes apart beside any blur, has its parent
  folded, as one whose kernel changed has. One whose blur grows, or changes under a wider one, is taken
  alone. A child that alone held how far a turned pixel stands and stands upright again has its parent
  folded too.

### Confirmation

- `an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares`,
  `a_blur_under_a_scale_of_the_axes_apart_is_scaled_with_its_box`
  (`crates/flui-layer/tests/scene_damage.rs`) and
  `a_stored_bound_keeps_the_strip_of_a_clip_nearest_to_what_it_cuts` (`scene_bounds.rs`).
- `a_pixel_that_shows_ink_through_a_clip_is_never_lost` (`crates/flui-layer/tests/clipped_ink.rs`) over
  random clips, sharp and blurred ink, scales, stretches and turns in the content, above it, in both and in
  a node between, against the pixels they share, as the
  ink is painted again, loses its effects and goes.
- `a_pixel_that_shows_ink_through_a_clip_in_a_motion_is_never_lost` (the same file) over the places of a track
  that turns or scales, between maps that scale the axes apart, with a second clip inside the track or none.
- `stored_bounds_are_a_function_of_the_version` and `rows_under_one_effect_keep_the_lists_bound`: what
  patches leave equals a fold of the version. `a_patch_over_a_list_reads_only_what_it_has_to`: a blur that
  grows in one row of a list, and a row that turns on, read none of the others.
- `a_turned_pixel_stands_beside_the_box_by_a_part_of_itself` and `a_chain_adds_no_less_step_by_step`
  (`crates/flui-layer/src/scene/geometry/to_surface.rs`): the distance at every angle and scale, and what
  a chain adds against what its map adds at once. `how_far_a_turned_pixel_stands_is_kept_in_pixels`
  (`scene_bounds.rs`): what a node keeps of it under each kind of step.

## Pros and cons of the options

### 1. The nearest strip, and a blur beside it

- Good, because it is exact in what it needs: every upright scale is one case.
- Bad, because it does not say how far the content is, so only a reader of the known chain drops it.

### 2. Two bounds

- Good, because a node under a scale of 1 or more keeps today's strip, and drops far content.
- Bad, because each node and scope holds a second rect, 32 bytes, and each fold fills both.
- Bad, because under a scale below 1 the whole clip counts as drawn: a page under a zoom enters every
  node with a clip in it.
- Bad, because it says nothing of a blur under a map that scales the axes apart.

### 3. The least scale seen

- Good, because the strip is as narrow as the scales above need.
- Bad, because the first frames of a zoom out fold every node below it, and the bound follows from the
  frames before and not from the version.

### 4. Clip chains of every frame

- Good, because nothing stored can be stale, and the whole chain is known.
- Bad, because a frame walks every primitive, where a frame of this scene visits what its patch changed.

## More information

For a turn inside a content two other forms were weighed. The whole clip in place of the strip needs no
number, and the cull then enters every node that holds a turned icon cut at the edge of a list. A box
grown at the turn by what a pixel reaches there needs the scale above: measured at a scale of 1, as it
was, it lost a pixel under a scale below 1, whose share of the ink's colour is at most 1/64 under a scale
alike on both axes and up to a quarter under one of the axes far apart.

A reader of the whole chain adds three pixels for a motion track that turns, whatever the maps around it.
Between maps that scale the axes apart, about six times in one or three times in one above the track and
in one below it together, a turned pixel can stand further beside what a clip left. The box a turn sweeps is
as many times larger as the map above stretches one direction more than another (`Sweep::under`), and covers
that: 5000 random layouts, scaled up to 100 times further along one axis than the other above the track and
below it, lost no pixel. That it always does is not proven.
