# ADR-0530: A tick redraws where its tracks stood and where they stand, counted from the image it is drawn over

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-25: §2, the bound of a scale and of a turn.
- **Supersedes:** [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  §5 only, the full repaint of a tick and the missing bound of a tracked transform
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (damage as the footprint of a patch, and its closure over filters);
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (what is drawn differently while it moves);
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) (a filter's reach)
- **Sources:** Chromium's compositor,
  <https://chromium.googlesource.com/chromium/src/+/main/cc/trees/damage_tracker.cc> (the damage of a
  surface is the old and the new rect of each layer that changed) and
  <https://chromium.googlesource.com/chromium/src/+/main/ui/gfx/geometry/transform_operations.h>
  (`BlendedBoundsForBox`, the box an animated transform sweeps)

## Context and problem statement

A scene that carries a motion track is drawn again by the raster side at each refresh, with nothing
sent by its owner (ADR-0439 §3). Each such tick repainted the whole target: a badge of 40 pixels that
slides for 300 ms cost the raster of the full window some 36 times at 120 Hz. In the scene's geometry
a tracked transform had no bound, so a change anywhere above one repainted the window too, for as
long as the track stayed in the scene, settled or not.

A tick differs from the picture before it only where a track shows its layer otherwise at the two
times. Both times are known, and so is the scene. The question: who computes that place, from which
two times, and what may the scene's stored bounds say about a layer whose place depends on the time?

## Decision drivers

- A partial frame draws the picture a full frame of the same time does, to the pixel.
- A tick costs what moved, and its damage takes no heap memory once its scratch is warm. A chain of
  more than sixteen steps from the window to a layer is the exception: it leaves the inline room.
- The time an image was drawn at has one owner. A frame can fail, be skipped, be drawn in the
  owner's turn or in a raster thread's, and a copy of the time kept elsewhere would miss one of them.
- A stored bound may be wide. It may not be wrong at any time.

## Considered options

1. Damage the swept bounds of each track at each tick.
2. Damage the old and the new place, the executor keeping the time of the slot's last draw.
3. Damage the old and the new place, the backend keeping the time beside the damage it owes.
4. Draw each moving layer into a texture of its own and composite the textures.

## Decision

Chosen option: 3, because the place between two ticks is never on the screen, and because the backend
alone knows what its retained image shows.

### §1. The damage between two times is where each layer was and where it is

`SceneVersion::track_damage(from, to, surface, scratch)` visits the version's tracked nodes, an index
each patch maintains. A transform whose `sample` differs at the two times adds its subtree's bounds
at `from` and at `to`; an opacity whose `composite_at` differs, a colour filter whose
`color_filter_at` differs, and an image filter whose `filter_at` differs, adds its subtree's bounds at `to`, the image filter's within the reach of the strongest blur of its motion; a
backdrop filter whose `filter_at` differs adds its box; a rounded clip whose shape differs adds a strip along the way
of each side that moved, as deep as its corners, and a box for each other corner whose radius differs, since all else it holds
shows as it did, or the box around both shapes where a round corner is under two device pixels, the radii leave less than a pixel of a side
or reach past each other, or the map above is uneven: the renderer may cut the whole edge otherwise there. While a clip moves the
renderer drops no link of a clip that repeats another, so it cuts one way at every tick. Strips that meet are parted on the line between two pixels, or the region would
join them into the box they surround. `sample`
includes whether the layer moves, so the tick a track settles at redraws a layer that lands on the
pixel grid (ADR-0425). The sum is closed over what filters and destination-reading chunks read, with
the scene's geometry at both times: glass over the way of a layer is redrawn when the layer leaves it
and when it arrives.

`SceneVersion::close_damage` takes the time the frame is drawn at for the same reason.

### §2. A bound that names no time holds at every time

The geometry of a scene is asked at a time or at any time. At any time a tracked transform is its
matrix at one reference place of the motion and a `Sweep`, what takes a box told from there to one
that holds it at every time, past overshoot and carried velocity included:

- a translation is told from its rest, and its sweep is the rect of the offsets it takes;
- a scale is told from its largest factor, where a filter's reach in device pixels is greatest too,
  and its sweep stretches a box to the middle and to the far side of its point;
- a turn is told from an angle of zero, and its sweep is the square of the disc a box turns in. Under
  a map that is not a turn and a uniform scale the disc is an ellipse, and the square grows by the
  ratio of the map's two stretches.

A scale and a turn add three device pixels: a pixel's diagonal once turned, and the pixel an edge is
smoothed over. A bound, a cull or a patch's damage under a tracked transform is the one at the
reference place grown by the sweep, which the matrices above map, and through nested tracks one after
another. Under a scale or a turn no clip above a filter's input cuts it, since the clip stands still
while its content moves. A patch that replaces a moving layer therefore damages every
place the old one can have been drawn at, and needs no time from the raster side. A sweep under a
perspective is one of the flat picture the camera shows, and is projected with it (ADR-0304 §4).

`MotionTrack::extent` may be wider than the motion, never narrower. A spring's is its values at its ends and its
first two turns, the widest ones, whether or not it settles before them. A curve's is the curve's own
least and greatest progress, and the peaks of its carry and arrival terms added to them.

Followers resolve against their leaders at rest at every time, as the renderer draws them.

### §3. The backend counts a tick from the image it holds

`FrameProtocol` keeps the time the tracks stand at in the image its owed damage is counted from. A
frame adds `track_damage` from that time to its own before it is planned, and the time moves on with
the damage owed: a frame that fails leaves both to the next. `RasterBackend::render` is given the
damage of the owner alone. The executor sends `Unchanged` with a tick, or `Full` where the slot owes
a full frame or the host's damage is off. `FullReason::TrackSampled` does not exist.

A tick whose tracks move nothing the window shows is skipped, so a tick drawn is not always a tick
presented. An owner that draws the ticks in its window's frames is told which
(`StepOutcome::ticks_presented`, `TracksRedraw`): the tracks stand at the frame's time for a hit test
either way, and only a present lets the display pace the next frame. The refreshes such ticks stood
for are not counted as missed.

A backend outside this repository that keeps an image between frames owes the same: `damage` is what
the scene changed, and `track_damage` is what the time changed.

### Consequences

- Good, because a tick costs the raster of what moved, and a tick that shows nothing new is skipped.
- Good, because a boundary that moves above a tracked layer damages two boxes, and a settled track
  left in the scene costs its own sweep and no more.
- Good, because the owner, the executor and the host know nothing of the time an image was drawn at.
- Bad, because a patch of a moving layer damages its whole sweep, which is wider than the two places
  a tick damages. Patches of a moving layer are rare beside its ticks.
- Bad, because a tick visits every tracked node of the scene, settled ones included.
- Neutral, because a tick over most of the window is a full frame by the threshold any damage has.

### Confirmation

- `flui-layer` `track_damage`: exact damage of a slide, a fade, a slide under a clip and one below
  glass; over random trees a tick's damage holds that of the patch between two scenes whose layers
  stand where the tracks have them, and a version's bounds hold at each tick.
- `flui-engine` `a_tick_over_the_retained_image_draws_what_a_full_frame_does`: ticks of springs,
  curves, a blur, a fade and two sheets of glass, with a patch midway, are partial frames equal to
  full ones pixel for pixel; `a_tick_of_a_scale_or_a_turn_draws_what_a_full_frame_does` is the same
  of scales, one through nothing, turns and one inside the other, and
  `a_tick_of_a_blur_draws_what_a_full_frame_does` and `a_tick_of_glass_draws_what_a_full_frame_does` of blurs and panes
  that clear and set in, and `a_tick_of_corners_draws_what_a_full_frame_does` of corners that open and close
  and `a_tick_of_sides_draws_what_a_full_frame_does` of sides that do,
  `a_tick_of_sides_holds_the_corners_that_stand` where they meet corners that differ, a pill and a card of their own shape.
- `flui-layer` `a_bound_holds_a_turn_and_a_scale_at_every_time` and
  `a_scale_about_the_middle_is_bounded_by_its_largest_box`.
- `flui-layer` `a_warm_ticks_damage_allocates_nothing`, closure included, and `flui-engine`
  `a_track_tick_allocates_nothing` for the executor.
- `flui-engine` `a_tick_that_changes_nothing_on_the_screen_is_no_present_and_no_late_one`, and
  `flui-runtime` `a_press_finds_the_tracks_where_the_last_frame_drew_them`.
- The compiler: `TrackSampled` is gone, and `close_damage` asks for its time.

## Pros and cons of the options

### 1. The swept bounds at each tick

- Good, because no one has to know the time of the last draw.
- Bad, because a card that crosses the window repaints the band it crosses at each tick.
- Bad, because a track whose sweep covers most of the window gains nothing.

### 2. The time kept by the executor

- Good, because the damage reaches the backend whole.
- Bad, because the executor learns of a skipped, failed or lost draw from the backend's answers, and
  each answer is a chance for the two to disagree. The owed damage is the backend's already.

### 3. The time kept beside the damage owed

- Good, because the two are one state with one owner, and every route to a frame passes it.
- Bad, because each backend that keeps an image has to add the tracks' damage itself.

### 4. A texture for each moving layer

- Good, because a tick is one textured quad, as Core Animation and Chromium's compositor draw it.
- Bad, because it takes memory for the layer's whole size, and a blend, a clip or a glass sheet above
  still reads what it moves over.
- Neutral, because it does not replace the damage: a compositor redraws the old and the new place of
  its quads too. It can be added below this decision.

## More information

Revisit §1 when a channel changes more than a layer's place or alpha: each new channel states how
far it reaches at a time, and over its whole motion.
