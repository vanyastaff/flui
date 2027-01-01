# ADR-0639: A run of a scroll states the way ahead of it, and the raster side drives the content along it

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (the tracks this adds one to), [ADR-0622](ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)
  (the one layer a scroll changes, and the space of a header that stays), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (§6, content scrolls by whole device pixels), [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (what a clip hides is not painted), [ADR-0209](ADR-0209-nested-scroll-connection.md)
  (who takes the steps of a run), [ADR-0641](ADR-0641-a-run-that-the-window-shows-by-itself-asks-for-its-frame-when-it-needs-one.md)
  (when the UI thread makes no frame of one)
- **Sources:** expo/exact@2c223b84 `llp/1172.002`, servo/servo@32c9103 `components/paint/touch.rs`,
  yvescomputer/hayai@9e199c2 `src/scrolling.rs`, longbridge/gpui-fast@e798282 `docs/scroll-layers.md`

## Context and problem statement

A list let go at speed stands still for as long as the UI thread is busy: each frame computes the offset, so a build
of 200 ms is a stop of 200 ms and a jump after it. The raster thread of Wayland, X11 and Windows draws motion tracks
by itself meanwhile (ADR-0439), and a scroll changes one layer (ADR-0622). Three things keep the two apart: the
offset of a run is known to the UI thread alone, no row past the edge is painted, and what stays in the window while
the content moves is held there by a layer that the UI thread changes each frame.

How does a run go on over a busy UI thread, with the application, its API and the picture of each frame as they are?

## Targets

| Target | Bar |
|---|---|
| UI thread blocked for 200 ms in a coast of 4000 px/s at 120 Hz, default cache | every refresh of the 200 ms shows the content at another place, rows in the whole window |
| The picture at a tick and the picture a frame of that time draws, with a stuck header | the same commands at the same device pixels |
| UI thread work over a coast that is never late | at most 3 % more |
| The longest frame of a coast | at most 1.5 times as long |

## Decision drivers

- The raster side runs no application code and reads nothing that the UI thread writes.
- Every run is served by one form: friction, bounce, spring, snap, an application's own physics, a curve of a wheel
  or a key.
- A frame that comes in time shows what it showed before.
- Nothing blank is shown.

## Considered options

1. The run states samples of its way for a short time ahead, anew in each frame.
2. Each kind of run is a closed form of `MotionTrack`.
3. The raster side runs the simulation.
4. The raster side goes on at the last speed.

## Decision

Chosen option: 1, because it is the only one that serves every run with what the UI thread knows exactly.

§1 **A `PathTrack` is a way ahead in samples.** It holds its start, a step, and a displacement and a speed at each
step, and answers a cubic between two samples, kept within the two. `AnimationController::samples_ahead` fills it
from the run the controller drives, at its time of the frame: 21 samples 16 ms apart, 320 ms of it. Before the start it is at zero,
after the last sample it stays there. A curve of a wheel and a simulation of an application give samples alike. The
code of the application is called on the UI thread, in the tick, as it is called for the frame's own value. Where
frames alone move stated motion (`ScreenTime::frame` is `None`), nothing is sampled.

§2 **The writer of a position states the path with the offset.** `ScrollOffsetWriter::set_pixels_along` is called by
the owner of the run in each tick; every other write of the offset takes the path away, and so do the end of the run,
its pause, a clock that no longer runs in real time (`AnimationRegistry::runs_in_real_time`) and the end of its scroll view. Only
a run that moves its own position alone states one: none does under a nested scroll connection of the application
(ADR-0209), in a viewport of another length than the run started in, or where a participant took a part of the step.
The first frame of a run shows no step of it and states the path of one that nothing encloses.
Taking a path away marks the viewport, so a run that is stopped is stopped on the raster side by the next frame.

§3 **A viewport keeps a reserve and states a `ScrollTrack`.** The rows a viewport lays out past its edges are as far
as its cache reaches, and farther where the path goes farther. A frame makes good what the content went since the
last one, or what it goes in a frame at the mean pace of the path where that is more, and adds a half of that, 30
logical pixels at least and 180 in all at most, of which it lays out no more than 200 anew. So the reserve grows at every
refresh rate, under every run of up to 180 pixels a frame, and before one that speeds up has done so, and no fling builds
it whole at once. The rows are painted where the path brings them into view within its time: the clip around the moved
space is asked about its own extent and about that extent along the path. The
clip of the semantics stays that of the cache. The layer of ADR-0622 §1 carries a `ScrollTrack`: the path, the offset
and the place it was laid out at, the offsets for which the rows are there, the ends of the content and the device
pixel ratio. At a time it stands at the offset of the path, held within the rows, and snapped by the rule of layout
(`ScrollRange::layout_pixels`, one function for both). A late UI thread then shows the edge of the reserve, and never
a place without rows. At `TrackTime::REST` it stands where layout put it; unlike another track it has no place it
comes to rest at, so a time past its path reads the end of the path.

A path may lead past the end of the content, where a run bounces. Content that turned out shorter in the frame the path
was stated in holds the track at its new end: the run meant the old one. A viewport that holds a track cuts what it
shows to its box, though nothing leaves it where it was laid out.

A sliver says in its geometry how far the content may move while a move of the picture shows the sliver as a layout
would (`SliverGeometry::moves_along`, a `MovesAlong` with a way back and a way on). Most move along freely. A wheel, a
carousel and a list with an effect by the place of an item do not at all, so their viewport states no track, lays out
no reserve and waits for the frame. In between is what changes over a stretch of the scroll: a header that shrinks
under the edge, a group whose end pushes its pinned header off, a clip that keeps its edge at the one of the viewport, a
pinned header that a floating one carries, a sliver that takes what is left of the window.
The track ends where the nearest such stretch begins, and the content stands there until the frame. A stretch farther
than 2000 logical pixels, or than a longer viewport, is left out, so that the geometry of a sliver far from it stays
equal from frame to frame. A sliver that holds others hands on the nearest of theirs.

The snapped places are on the device grid, so such a layer is at rest for the engine (ADR-0425 §2, §3) and its text is
drawn as in any frame.

§4 **What stays in the window states for how long.** `PaintContext::paint_child_in_own_space` takes a `StaysWithin`:
the offsets, relative to the one laid out, between which the child keeps its place in the window; past them it goes
with the content. Its layer carries the `ScrollTrack` of the space around it with that range. A header that pins
gives where its own place comes back, and one before the `center` the same stretch the other way. One that is yet to
come to the edge stops where the pinned slivers before it end, so the constraints of a sliver say how far its start is
from the edge (`edge_distance`) and how much of the edge those slivers hold (`preceding_obstruction`).
The first header of a viewport holds while the content is pulled past its start (`starts_viewport`). Of a list of
sections each header in the reserve is painted over the rows with its own range, so one takes the place of another with
no frame between. A child that is a repaint boundary has such a
layer too, since the layer of its slot moves with the content. A content that holds such a layer is not taken over
unwalked while the track around it is another one.

§5 **The thumb of a scrollbar** is ink in motion (`InkMotion`) on the same track, by its own share of the offset and
to whole device pixels. Past an end of the content the thumb shrinks, which only a frame draws, so it stands there.

§6 **What reads the offset starts from the one shown.** A contact, a wheel, a key and a request of a screen reader
bring the position of a late run first to the offset the next refresh shows, which the path answers for
`ScreenTime::shown`; a scrollbar takes its thumb there; and content that changed its extents starts its next run there,
with the speed of the path unless that came to an end that is none any more. A
run is late once the window shows a time two refreshes past the frame that stated the path. Without it the content
would jump back by what the raster side moved it.

§7 **A hit test does not guess at rows that moved by themselves.** A contact catches a coast and reaches no content
(ADR-0208), so what is under it does not matter. A wheel's easing is not caught: a click in it is hit tested at the
offset laid out. Once the run is late, by the rule of §6, and the content stands elsewhere, the viewport keeps the hit
and no row gets it (`RenderObject::keeps_hits_at`).

### Consequences

- Good, because a UI thread that is late by up to 300 ms does not stop a fling, a wheel or an animated scroll on Wayland,
  X11 and Windows, in every application, with nothing to turn on.
- Good, because the same path lets the UI thread sleep during a coast (ADR-0641).
- Neutral, because hosts that draw on the UI thread (macOS, Android, iOS, the web) gain nothing yet and pay nothing.
- Bad, because a frame of the first second of a coast over cheap rows takes 5, 9 and 15 µs more at 1020, 4020 and
  7980 px/s (34, 57 and 77 µs before), 12 % more instructions, where the target is 3 %: most of it is the rows of the
  reserve, which are in the tree and the scene sooner, and some 1.5 % the samples of the path. The longest frame takes
  1.45 times as long at most, 139 µs for 95. The UI thread gets more than that back: it sleeps during the coast (ADR-0641).
- Bad, because a freeze of 200 ms in the first eighth of a second of a fling at 4000 px/s meets the edge of the rows
  laid out so far, and the list stands there.
- Bad, because rows up to some 1000 pixels ahead are built sooner and hold memory for the time of a fast coast.
- Bad, because what an application moves by listening to the offset stands while the content goes on, as on the web.
- Bad, because what depends on a layout stands until the UI thread is back. The content stops where a header begins to
  shrink, or the end of a group to push its header; while a floating header carries a pinned one, or its rows give way
  to it; where a sliver takes what is left of the window; and under a decoration that stays with a pinned header. A
  floating header that is out of the window does not come in, and a list of sections that runs back past the place of
  its stuck header shows none of the section before.
- Bad, because some pictures of that time are not the ones a frame draws: a header that pins below a floating one comes
  to where that one stood at the last frame, one below another that goes with the content leaves it where the content
  is pulled past its start, and a pinned header of one extent that its delegate shows by how far it is scrolled keeps
  the look of the last frame.
- Bad, because a wheel, a carousel and a list with such an effect stand for as long as the UI thread is busy, as they
  did, and so does a list while the clip around one of its slivers follows the edge.
- Bad, because an application's own sliver that holds a child at the edge with `paint_child` leaves the edge with the
  content for that time; `paint_child_in_own_space` holds it.
- Bad, because a click in a wheel's easing is lost where the UI thread is more than two frames late.
- Bad, because an input during a freeze waits for the UI thread as before, and the content goes on until then.

### Confirmation

- `crates/flui-layer/src/track/path.rs` and `scroll.rs`: the samples against the runs they are taken from, the holds
  at the rows and at the ends, the snap against layout's.
- `crates/flui-objects/src/sliver/viewport/way.rs`: the growth of the reserve, and where a track ends.
- `crates/flui-widgets/tests/scroll_ahead.rs`: over a fling, an animation forward and back and a wheel, each tick of
  200 ms against the picture of a frame at that time, with headers of each kind, in each viewport; an input in the
  middle; content that changes under the run; what waits for the application.
- `crates/flui-engine/tests/tracks.rs`: a raster thread over an owner that is blocked.
- The numbers of the consequences: 60 frames of a coast at 1020, 4020 and 7980 px/s in a release build, before and
  after, by the clock and under callgrind.

## Pros and cons of the options

### 1. Samples of the way ahead

- Good, because the run is asked through what it already answers, its value and speed at a time.
- Good, because a path ends by itself: a UI thread that never returns leaves no content in motion.
- Bad, because a coast takes 21 evaluations and one allocation in each frame.

### 2. A closed form for each run

- Good, because one statement holds for the whole run.
- Bad, because a friction, a bounce (friction, then a spring), a snap and a clamped coast are each a form, and an
  application's `Simulation` is none.

### 3. The simulation on the raster side

- Good, because nothing is sampled.
- Bad, because a simulation is application code, may hold what is not `Send`, and its failure would be one of the
  raster thread.

### 4. The last speed

- Good, because a browser does so for a finger it only saw samples of.
- Bad, because a coast that slows down or ends at an edge is overshot and comes back.
