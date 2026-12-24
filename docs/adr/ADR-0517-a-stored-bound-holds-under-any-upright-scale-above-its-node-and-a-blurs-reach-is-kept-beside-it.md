# ADR-0517: A stored bound holds under any upright scale above its node, and a blur's reach is kept beside it

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §8 for its stored bounds only (two bounds for each node, one read where the chain above scales by
  less than 1); §8's paint stands
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §4 (what a stored bound is for, and how a patch refits it),
  [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (a chain takes each transform by what it makes of the plane),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) §3
  (the paint walk's own measure of the same pixel)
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
| A blur was grown in its own space and mapped after, so under a scale of `(1, 0.1)` the bound held a tenth of it along the second axis | `a_blur_under_a_scale_of_the_axes_apart_reaches_as_far_along_both`, the same file |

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
   bound, how far a blur in it reaches; and of a clip that cuts a blur, the whole clip.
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
- **A turn.** A turn or a shear above the node tilts the pixel, which then touches the two beside a
  corner of the strip. The reader, the cull or a footprint, knows the chain and grows the box by what
  a pixel reaches there (`ToSurface::reached`). Where a clip layer that cuts what it holds stands
  under the turn in one content, it is kept whole, since how far a pixel reaches there is the scale's
  above to say.
- **The blur.** A scope carries, beside its box, how far its widest blur reaches in units of its space,
  the blur itself being in the box:

  ```rust
  // flui-layer, crate-private
  struct Scope {
      local: Reach,
      spread: f64,
      kernel: f64,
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
  blur or under a turn, so a cull can enter a node that shows nothing there, and a node that moves
  damages the clip it does not fill. A cull drops the chunk by the known chain.
- Bad, because every node, scope and block of siblings holds one `f64` more.
- Bad, because one length cannot say along which axis a blur was stretched: one that a scale of
  `(10, 1)` in the node stretched, and a scale of `(0.1, 1)` above it undoes, is bounded as ten times
  as wide as it is drawn. The bound over-reports for as long as the two stand.
- Neutral, because a child that begins or ends to blur, one whose blur draws in from the widest with no
  slot beside it as wide, or one under a map that scales the axes apart beside any blur, has its parent
  folded, as one whose kernel changed has. One whose blur grows, or changes under a wider one, is taken
  alone.

### Confirmation

- `an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares`,
  `a_blur_under_a_scale_of_the_axes_apart_reaches_as_far_along_both`
  (`crates/flui-layer/tests/scene_damage.rs`) and
  `a_stored_bound_keeps_the_strip_of_a_clip_nearest_to_what_it_cuts` (`scene_bounds.rs`).
- `a_pixel_that_shows_ink_through_a_clip_is_never_lost` (`crates/flui-layer/tests/clipped_ink.rs`) over
  random clips, sharp and blurred ink, scales, stretches and turns, against the pixels they share, as the
  ink is painted again, loses its effects and goes.
- `stored_bounds_are_a_function_of_the_version` and `rows_under_one_effect_keep_the_lists_bound`: what
  patches leave equals a fold of the version. `a_patch_over_a_list_reads_only_what_it_has_to`: a blur that
  grows in one row of a list reads none of the others.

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

Of a turn inside a content the scale above stays unknown where the clip under it is not a layer of the
same content folded with it: a clip of a display list, one in a child node, and a clip layer in an
effect that the cull reads alone. The box then grows by a pixel measured at a scale of 1, which stays
as [a gap](../gaps.md#a-clip-in-a-nodes-own-content-under-an-ancestors-scale-below-1). Closing it takes
the whole clip beside the strip in every scope, option 2's memory. The pixel it would save has at most
1/64 of the ink's colour stale under a scale alike on both axes, and up to a quarter under one of the
axes far apart, which takes a stretch below 1 over a turned clip in one scene.
