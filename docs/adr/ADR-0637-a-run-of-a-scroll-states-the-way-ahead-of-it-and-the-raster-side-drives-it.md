# ADR-0637: A run of a scroll states the way ahead of it, and the raster side drives the content along it

- **Status:** Accepted (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (the tracks this adds one to), [ADR-0622](ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)
  (the one layer a scroll changes, and the space of a header that stays), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (§6, content scrolls by whole device pixels), [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (what a clip hides is not painted), [ADR-0209](ADR-0209-nested-scroll-connection.md)
  (who takes the steps of a run)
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
step, and answers a cubic between two samples, kept within the two. `AnimationController::ahead` fills it from the run
the controller drives, at its time of the frame: 15 steps of 16 ms. Before the start it is at zero, after the last
sample it stays there. A curve of a wheel and a simulation of an application give samples alike. The code of the
application is called on the UI thread, in the tick, as it is called for the frame's own value.

§2 **The writer of a position states the path with the offset.** `ScrollOffsetWriter::set_coming(Option<PathTrack>)`
is called by the owner of the run in each tick; every other write of the offset takes the path away. Only a run that
moves its own position alone states one: a run under a nested scroll connection of the application (ADR-0209), one
whose clock does not run in real time (`Vsync::runs_in_real_time`), and one in a viewport of another length than it
started in do not. A scrollable above it takes only what is left at the edge, where the path ends. Taking a path away marks the viewport, so a run that is stopped is stopped on the raster side by the next frame.

§3 **A viewport keeps a reserve and states a `ScrollTrack`.** The rows a viewport lays out past its edges are as far
as its cache reaches, and farther where the path goes farther: by at most 120 logical pixels more in each frame, so
that a fling does not build its whole reserve at once. They are painted where the path brings them into view within
its time: the clip around the moved space is asked about its own extent and about that extent along the path. The
layer of ADR-0622 §1 carries a `ScrollTrack`: the path, the offset laid out, the offsets for which the rows are
there, the ends of the content and the device pixel ratio. At a time it stands at the offset of the path, held
within the rows, and snapped by the rule of layout (`ScrollRange::layout_pixels`, one function for both). A late UI
thread then shows the edge of the reserve, and never a place without rows. At `TrackTime::REST` it stands where
layout put it.

The snapped places are on the device grid, so such a layer is at rest for the engine (ADR-0425 §5) and its text is
drawn as in any frame.

§4 **What stays in the window states for how long.** `PaintContext::paint_child_in_own_space` takes a `StaysWithin`:
the offsets, relative to the one laid out, between which the child keeps its place in the window; past them it goes
with the content. Its layer carries the `ScrollTrack` of the space around it with that range. A stuck row of a list
gives both ends, a header that pins gives where its own place comes back. A content that holds such a layer is not
taken over unwalked while the track around it is another one.

§5 **The thumb of a scrollbar** is ink in motion (`InkMotion`) on the same track, by its own share of the offset.

§6 **A press stops the content where it is seen.** A contact, a wheel or a key that takes a run over first brings the
position to the offset shown at that moment: the path at `Vsync::shown_time`, which the presentation answers from the
ticks of its raster side, or from its last frame where frames move the tracks. Without it the content would jump
back by what the raster side moved it.

### Consequences

- Good, because a UI thread that is late by up to 240 ms does not stop a fling, a wheel or a key scroll on Wayland,
  X11 and Windows, in every application, with nothing to turn on.
- Good, because the same path lets the UI thread sleep during a coast, which another record may decide.
- Neutral, because hosts that draw on the UI thread (macOS, Android, iOS, the web) gain nothing yet and pay the 3 %.
- Bad, because rows up to some 1000 pixels ahead are built sooner and hold memory for the time of a fast coast.
- Bad, because what an application moves by listening to the offset stands while the content goes on, as on the web.
- Bad, because a header that changes its height with the scroll stands at its last height until the UI thread is back,
  a header pushed off by the next one of a `SliverMainAxisGroup` stays for that time, and one that comes up below
  another pinned one goes on to the edge.
- Bad, because an input during a freeze waits for the UI thread as before, and the content goes on until then.

### Confirmation

- `crates/flui-layer/src/track/path.rs` and `scroll.rs`: the samples against the runs they are taken from, the holds
  at the rows and at the ends, the snap against layout's.
- `crates/flui-widgets/tests/scroll_ahead.rs`: over a fling, a wheel and a key, in each direction, each tick of
  200 ms against the picture of a frame at that time, with a stuck header; a press in the middle; a run under a
  connection; the growth of the reserve.
- `crates/flui-engine/tests/tracks.rs`: a raster thread over an owner that is blocked.
- `cargo nextest run -p flui-widgets --test perf`: the frames of a coast.

## Pros and cons of the options

### 1. Samples of the way ahead

- Good, because the run is asked through what it already answers, its value and speed at a time.
- Good, because a path ends by itself: a UI thread that never returns leaves no content in motion.
- Bad, because a coast takes 16 evaluations and one allocation in each frame.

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
