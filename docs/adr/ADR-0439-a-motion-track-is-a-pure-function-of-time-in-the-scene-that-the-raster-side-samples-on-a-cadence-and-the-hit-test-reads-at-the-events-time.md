# ADR-0439: A motion track is a pure function of time in the scene, which the raster side samples on a cadence and the hit test reads at the event's time

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Superseded-by:** [ADR-0530](ADR-0530-a-tick-redraws-where-its-tracks-stood-and-where-they-stand.md) for §5 only
- **Revised:** 2026-12-23: §3, a raster thread asks the window for a tick's room, and again where it has none. 2027-01-01: §1, the content of a viewport has a track with no place it comes to rest at, and §4, it may keep a hit to itself (ADR-0639)
  2026-12-24: §3 and §4, a frame's tracks are drawn as of its own time until it is seen, an owner that turns the
  executor itself draws them in its windows' frames, and tracks cut on their way are owed a frame.
  §6, every frame that shows its tracks at rest reports it. §3, a scene is submitted again where its tracks
  are due at another interval, and the slot counts its ticks.
  2026-12-25: §2, a transform track scales or turns too, a retargeted curve arrives with no velocity, and
  a widget states a run as a track only while runs move with the frame clock.
  2026-12-30: §2, the layer that draws a decoration draws any picture of time (ADR-0606).
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the executor and the slot record this builds on),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (the
  retained scene a track is stated in, and the damage a tick cannot take from a patch),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (a transform states whether it is moving),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (what may cross a thread), [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) (the
  clock an event's time counts on),
  [ADR-0325](ADR-0325-a-context-is-bound-as-ctx-and-a-description-builder-has-no-with.md)
  (`try_new`, bare builder names)
- **Sources:** Core Animation's presentation layer,
  <https://developer.apple.com/documentation/quartzcore/calayer/presentation()>; UIKit's
  `allowUserInteraction`,
  <https://developer.apple.com/documentation/uikit/uiview/animationoptions/allowuserinteraction>;
  SwiftUI's `Spring` and its `settlingDuration`,
  <https://developer.apple.com/documentation/swiftui/spring>; Android's `RenderNodeAnimator`
  (`frameworks/base/graphics/java/android/graphics/animation/RenderNodeAnimator.java`); Chromium's
  compositor animations, <https://chromium.googlesource.com/chromium/src/+/main/cc/animation/README.md>;
  CSS Transitions Level 1, "Faster reversing of interrupted transitions",
  <https://www.w3.org/TR/css-transitions-1/#reversing>; WebKit's `UnitBezier`
  (`Source/WebCore/platform/graphics/UnitBezier.h`)

## Context and problem statement

Every animated frame of FLUI is built by the UI thread: an `AnimationController` ticks on the
frame clock, the widget rebuilds or its render object patches its layer, and the raster executor
(ADR-0305) draws the frame it is sent. A UI thread held for 50 to 100 ms by a long build, a
layout of a large list or a run of destructors therefore freezes every animation on screen for that
long, although the raster thread and the GPU are idle and the animation's whole future was known
when it started. Flutter has the same shape (a `Ticker` runs on the UI isolate, and the raster
thread draws what it is given) and the same jank.

The frameworks that move animation off the UI thread pay for it at the seam. Core Animation runs
an animation in the render server and keeps two trees: the model layer holds the end value at
once, the presentation layer approximates what is on screen, and a hit test reads the model unless
the caller asks the presentation layer by hand, so a moving button is hit where it will be. UIKit
turns user interaction off during an animation by default for that reason. Android's
`RenderNodeAnimator` animates a property on the RenderThread and writes the view's own value only
when it ends. Chromium's compositor animates transform and opacity on its own thread, while the
main thread ticks a copy of the animation for style and hit testing, at the main thread's time.
In each, the two sides hold a value apiece and agree by message, late.

The targets a design has to meet:

## Targets

| Target | Bar | Held by |
|--------|-----|---------|
| Frames while the UI thread is blocked | 9 or 10 frames one 120 Hz refresh (8.33 ms) apart in 80 ms in which the owner sends nothing | `flui-engine` `tracks::the_raster_thread_draws_a_spring_while_the_owner_is_blocked` |
| Heap per raster tick | 0 allocations, 0 reallocations over 120 ticks | `flui-engine` `a_track_tick_allocates_nothing`, `flui-layer` `sampling_a_track_allocates_nothing` |
| Hit test against the drawn matrix | the edge of a moving button is hit within 1 physical pixel of where the sampled layer draws it (asserted 0.5 px inside and outside), at the start, mid-flight, at the settle time and at rest | `flui-objects` `harness_a_tracked_transform_is_hit_where_its_track_puts_it`, `flui-engine` `a_tracked_layer_is_drawn_at_its_tracks_value_at_the_sampled_time` |
| Retarget | value and velocity continuous at the switch, spring and curve | `flui-layer` `a_retargeted_track_keeps_value_and_velocity` |
| Settle | the stated rest distance (0.5 physical px, so 0.5 / ratio logical) bounds the motion left at `settles_at`, and from then on the value is the target exactly | `flui-layer` `a_spring_holds_its_rest_from_the_time_it_settles` |

Which value carries an animation from the UI side to the raster side, who owns its state, and how
does a pointer event find the button where the screen shows it?

## Decision drivers

- The frame path takes no lock on per-node state, and state two threads share needs a crossing
  ADR-0323 §2 names. A value the raster side writes and the UI side reads is such state.
- One owner for each piece of state: the defects of the surveyed frameworks are two copies of an
  animation's value that agree by message.
- A hit test answers for the pixels the user saw when the event happened, not for where the
  animation will end and not for where the UI thread's clock says it is now.
- The raster tick runs at the display's refresh rate and allocates nothing.
- An interrupted animation keeps its velocity. A CSS transition reversed mid-flight starts again
  from the current value at zero velocity, which reads as a hitch.
- The retained scene is immutable once published (ADR-0304); the raster side holds a version by
  `Arc` and never patches it.

## Considered options

1. Keep every animated frame on the UI thread.
2. Raster-side animators that own the animated value, with a completion message and a second
   tree for readers (Core Animation, `RenderNodeAnimator`, Chromium's compositor).
3. A value cell both threads share: the raster side writes each sampled value, the UI side reads
   the newest.
4. A track as a pure function of time stated in the scene, which each side evaluates for the time
   it needs.
5. Option 4 with every draw of a version a function of time: any layer or paint property may carry
   a track, and the engine samples the whole version.

## Decision

Chosen option: 4, because a function of time needs no owner beyond the scene that states it. The
raster side evaluates it for the tick it draws, the UI side evaluates the same function for the
time of the event it routes, and both get the same number with nothing shared but an immutable
value. Option 5 is the same design carried to every property, and the channels beyond translation
and alpha are added to it one at a time.

### §1. A track is a value: `MotionTrack`, on the clock events are stamped with

```rust
pub struct TrackTime(u64);              // nanoseconds since MonotonicClock::epoch()
pub enum MotionTrack { Spring(SpringTrack), CubicBezier(CubicBezierTrack), Repeat(RepeatTrack) }  // #[non_exhaustive]
pub struct TrackSample { pub value: f64, pub velocity: f64 }

impl MotionTrack {
    pub fn evaluate(&self, at: TrackTime) -> TrackSample;
    pub fn settles_at(&self) -> TrackTime;
    pub fn try_retarget(&self, at: TrackTime, to: f64) -> Result<Self, TrackError>;
}
```

`flui_layer::track` holds the types. A `MotionTrack` is `Copy`. A track holds no clock, no callback and no
interior state, and `evaluate` is a closed form: a spring's displacement in its under-damped,
critically damped and over-damped cases, and a cubic Bézier easing whose parameter is found by
Newton's method with a bisection behind it, as WebKit's `UnitBezier` does. A constructor that can
refuse is `try_new` and answers `TrackError` (non-finite input, a spring that never rests, a curve
whose control points leave the unit interval in time).

`TrackTime` counts nanoseconds from `MonotonicClock::epoch()`, the numbering of
`flui_platform::EventTime` (ADR-0207 §2), so an event's time names a track time by identity and a
manual clock drives both. `TrackTime::REST` is the end of the timeline: every track evaluated
there is at its target, which is what a reader that names no time gets. The content of a viewport alone stands there
where layout put it, and is asked at each other time (ADR-0639 §3).

A `RepeatTrack` goes evenly from one value to another in a period and begins again, for a motion that
has no target: a spinner's turn, the sweep of a loading placeholder. `stepped` holds it at places
evenly apart instead. It settles at `TrackTime::REST`, which is never, and a reader that names no time
gets the value it starts from. The place in the period is a remainder of whole nanoseconds, so it is
as even after a year as at the start. Retargeted, it ends in a straight curve of one period.

### §2. A track lives in the layer it moves

```rust
impl TransformLayer {
    pub fn tracked(base: Matrix4, track: impl Into<Arc<TransformTrack>>) -> Self;
    pub fn sample(&self, at: TrackTime) -> (Matrix4, Motion);
}
impl OpacityLayer {
    pub fn tracked(track: impl Into<Arc<MotionTrack>>, offset: Offset<f64>) -> Self;
    pub fn composite_at(&self, at: TrackTime) -> GroupComposite;
}
```

A `TransformTrack` is one movement in the parent's space: a translation (one `MotionTrack` per axis),
a uniform scale about a point, a turn about a point (one `MotionTrack` each), or the scroll of a viewport along
a path ([ADR-0639](ADR-0639-a-run-of-a-scroll-states-the-way-ahead-of-it-and-the-raster-side-drives-it.md)), which has no place it comes to rest at. The layer's matrix at
`at` is `track.matrix_at(at) * base`, and `transform()` is that at rest, so every reader that names no
time (semantics, a follower's link) sees the resting place. A turn is told by its angle and not by
two matrices, so half a turn has a direction and no box is sheared on the way. An opacity layer's alpha is its
track's value clamped to `0.0..=1.0`. The track of an image filter layer or a backdrop filter layer
is a `BlurTrack`, a Gaussian whose
standard deviation follows a `MotionTrack`: `filter_at(at)` is the blur drawn then, and `filter()`,
which every reader of a bound takes, the strongest of the motion. The track of a rounded clip layer, by arcs or by a
superellipse, is a `ClipTrack`: a box, and a `ClipMotion` that holds a `MotionTrack` for the inset of each side and the
radius of each corner; `clip_rrect_at(at)` is the shape drawn then and `clip_rrect()` the one at rest. One progress between
two shapes would be an eighth of the memory, and lose the speed of a side as a run is turned midway to a third shape. The track
of a colour filter layer is a `ColorTrack`, a `MotionTrack` for each component of a colour in premultiplied Oklab, the space a
colour is animated in: `ColorFilterLayer::tint(track)` gives all it draws the colour of the time in place of its own
(`BlendMode::SrcIn`), so ink recorded once in opaque white, a fill, letters or an icon, changes its colour with no paint. The
engine puts the colour into the instances of boxes and letters it draws, with no target of its own where their ink does not touch
or the colour is opaque (`try_elide_opacity_segment`), so a tick is then the ordinary draw in another colour, to the pixel. Other ink
takes a target and the filter's pass, its letters weighed by the contrast of the colour they are to get. A `MeshMotionLayer` shows a
mesh gradient of its subtree with the points and colours of a `MeshTrack`: the mesh it rests at and a sum of runs, each of
which moves every point its own way by one weight, a `MotionTrack` that fades from one to zero or a sway without end. A
mesh sent to a third one midway goes on with the speed each point had: the runs before go on beside the new one. Those
that would end after it fold into two that end with it, and so do all once they are eight, so the runs stay few however often
it is sent, and a tick costs a sum over the points. One progress
between two meshes would lose that speed, and a track for each number of each point would cost a hundred evaluations a
tick on a mesh of 3 by 3. The command below the layer draws a mesh that fills its box, which bounds what any other shows
there, and the engine keeps no recording of it. The lens of a `BackdropFilterLayer` is a `LensTrack`, the same sum of runs
over the radii, bevel, depth, dispersion and light of a `GlassLens`. A number a lens leaves to its pane is a share of what
the pane gives, so it blends with a stated one on a pane of any size; the light turns the short way round, and the curve of the
corners is that of the last lens at once.

A `PictureMotionLayer` draws a picture that is a function of time: a line lit in parts
(ADR-0606), or the decoration a `DecorationTrack` has, the fill, gradient, border, corners and shadows of a
box at once, in place of its subtree, whose one command draws nothing and tells how far any decoration of the motion
reaches: a tick repaints that. A track sent on blends what it shows into the new decoration by a weight that goes from one to
zero. What it shows goes on moving under that, so a box turned midway goes on at the speed it had, where all the decorations
blend evenly (`BoxDecoration::blends_evenly_with`): the same parts, in one shape, with gradients of one kind. Among others
it is held as it stood: a blend of unlike ones switches at its half, and under another blend that would show as a flash of a
decoration that was called off. Each blend is `BoxDecoration::lerp`, the one the
tree animates by, so a motion looks the same whichever side draws it, with images, stops that differ and
shapes among it. It blends six decorations at most; the ones before stand still, and little is left of them to see. A sum of runs, as a mesh has, would need every number of a
decoration laid out in one list, and two decorations have different ones: another count of stops or shadows, a border on
one side alone. A track for each part would need a layer for each, and their order to be that of the painter. The first
decoration of a track can be a motion without end between two, evenly or there and back. There is no
side table of animations keyed by node: the track is content of the scene version, published and
retired with it, and a patch that replaces the layer replaces the track.

A configuration states a track from the render tree by the hook `transform`, whose `Pose` carries it in
place of the matrix (ADR-0521 §6), and `RenderObject::paint_effects` does in the old form. A change of
track on a layer that stays is `COMPOSITED_LAYER_UPDATE`: the layer is patched and its subtree is not
repainted. `RenderAnimatedTransform::with_track` states the motion of the animated value in its own
units, one track or a pair as the kind of movement asks, which takes the animation's place until it
settles, and `RenderAnimatedOpacity::with_track`
the motion of an alpha in the same way (`PaintEffects::fade`). `RenderAnimatedBlur::with_track` states
the one of a blur (`PaintFilter::image`),
and `RenderAnimatedBackdropBlur::with_track` the one of the glass it paints (`PaintContext::with_backdrop_filter`), a fragment scope, so
it is stated and settled by a paint of the boundary; `with_lens_track` states the one of its lens beside it. `RenderAnimatedClip::with_track` states the one of the sides
and corners of its clip (`PaintClip`), and `RenderContainer::with_color_track` the one of its background, a fragment scope too
(`PaintContext::with_tint`). `RenderAnimatedMeshGradient::with_track` states the one of its mesh
(`PaintContext::draw_moving_mesh`), and `RenderAnimatedDecoratedBox::with_track` the one of its decoration
(`PaintContext::draw_moving_decoration`). A painter states the one of a colour it draws in
(`CustomPaintContext::draw_in_moving_color`), and those of a drawing's transform and alpha, recorded once as it
stands at rest inside a clip that stands (`CustomPaintContext::draw_in_motion`, an `InkMotion`): it is told when its tracks rest (`CustomPainter::motion_settled`) and called to
paint again, so it runs at the start and at the end of the motion. A hit meets the shape at rest, whatever its time: the event's time moves what a track carries, and a
clip carries nothing.

A widget states a run as a track only where the track is that run: its motion has a closed form of
`MotionTrack`, and runs move with the frame clock now (`AnimationRegistry::runs_in_real_time`: no registry above
is muted, the motion clock is at its own rate, motion is not reduced and the host scales no
duration). Any other run is an animation of the UI thread, by the same formula.

A run that ends may keep the form it began in. One that never ends would keep it for good, so a widget
states a motion that repeats through a `RepeatingMotion` (`flui-widgets`): it is a track while runs move
with the frame clock and an `AnimationController` otherwise, and `AnimationRegistry::listen_pace`, which tells of
each change that may alter that answer, has it go from one to the other at the phase shown. While it
is a track the tree makes no frame of it, however long it runs, and a busy UI thread does not stop it.

### §3. The raster side draws a moving scene again at each tick of its cadence

```rust
pub struct TrackCadence { anchor: TrackTime, interval: NonZeroU64, held: u64 }
impl TrackCadence { pub fn seen_at(self, seen: TrackTime) -> Self; pub fn tick_drawn_at(&self, now) -> TrackTime; }
impl SceneSnapshot { pub fn cadence(self, cadence: TrackCadence) -> Self; }
trait RasterBackend { fn render(&mut self, slot, frame, scene, damage, at: TrackTime) -> Result<PresentOutcome>; }
pub enum Ticks { Due, None, InFrame { slot: SlotId, at: TrackTime } }
impl RasterExecutor { pub fn step_with(&mut self, ticks: Ticks) -> StepOutcome; }
impl RasterSender { pub fn take_tracks_cut(&self, slot: SlotId) -> bool; }
trait FrameSink { fn draw_tracks(&mut self, at: TrackTime) -> TracksDrawn; } // `OnCadence` on a raster thread
```

The owner states the cadence with the frame: the frame's time, which its animations show, the interval of
the window's tracks (the display's refresh, or what the host tells: `FrameRequest::track_interval`), and the
refresh the frame is seen at, where the host names it
(`FrameRequest::target_present`; an interval after the frame's time otherwise). While a track of the frame
still moves, the slot keeps the frame (`executor::tracks::TrackedScene`) and draws it again once per tick,
until the tick at or past `SceneVersion::tracks_settle_at()`. The tracks stand where the frame's animations
do and move by whole refreshes beside them, in one of three ways:

- **A raster thread** draws by its clock (`Ticks::Due`): it waits for a ring or for the next tick,
  whichever is first, so it draws at the cadence while the owner sends nothing. A turn that comes several
  ticks late draws the newest one. A picture drawn before the refresh its frame is seen at shows the tracks
  at the frame's time, and one drawn within an interval from then on, which is seen an interval later, shows
  them an interval later. By the clock alone a frame whose work ends now before a refresh and now after it
  would show two times. A frame does not take back what a tick showed before it.
- **An owner that turns the executor itself** draws them in its windows' frames, each at the frame's own
  time: a frame with a scene draws it so, and after one without the kept scene is drawn again
  (`Ticks::InFrame`). The runtime asks its sink for that in each frame, after the frame's scene is submitted
  and before hover is read (`FrameSink::draw_tracks`), and asks for the next frame while a track moves, as
  for a running animation of the tree. So the host paces them at the display's rate, and each frame draws the
  scene once. No timer
  does either: one that ends as a refresh begins races the display's callback of that refresh, and a frame
  it asks for too late waits for the next.
- **Frames alone** move them where the host draws when it likes and has no clock beside its frames
  (`RuntimeHostServices::with_tracks_in_frames`, an interface in an application's own loop, ADR-0554 §4). While
  a track is on its way each frame at a later time publishes the scene again, painting nothing.

A raster thread asks the slot's window before each tick but the last whether it has room
(`RasterBackend::tick_has_room`), and draws none without. The window refuses while its swap chain is
full or shows a frame of its own yet to be seen, and for one about to come, which draws the same tracks:
on Win32 a tick would take the room that it waits for (ADR-0495 §2). That frame may turn out to have
nothing to draw, so the thread asks again every quarter of the interval until the next tick is due, and
the refresh shows the tick instead. A tick that had room and presents nothing says so
(`tick_not_presented`).

Nothing but a scene states the interval. So while a track moves and is due at another rate than the scene
submitted last says, on another display or as the machine begins or ends to save energy (ADR-0518), the
window's next frame submits its scene again though nothing in it changed, and the energy saver asks for that
frame. A rate within a sixteenth of the stated one is another measure of the same.

The slot counts the ticks it showed and those **passed over** (`SlotStatus::ticks`), for a performance span:
the ones due between two draws that show a moving track, each a tick or a frame, before the tracks settled.
The later draw counts them, also after a draw that failed. The wait of a window that nobody sees, and that of
a scene with no track, counts none.

A frame with no cadence, or with no track, is drawn at `TrackTime::REST` and asks for no tick.
The executor reads its clock for a frame or a slot that has a track and for no other.

A tick is not a frame of the owner's: it writes no settlement and takes no room in the slot's
ring. The frame's stamp goes to the backend again with each tick. The ticks end with their tracks on
their way when one was not shown, was refused or panicked, and when the slot was hidden, configured
again or let its painter go. The owner is woken with the word that they were cut
(`RasterSender::take_tracks_cut`), beside the failure (`SlotFailure`) if there is one, and repaints
the window, a hidden one once it is seen: nothing else would ask for a frame where nothing else
changes, and that frame draws the same tracks at its own time. From there it is a frame like any
other: retried and paced where it is not shown (ADR-0335), not retried where the renderer panics on
it as well (ADR-0334 §4). A slot dropped with a kept frame drops it contained.

### §4. A hit test reads the tracks at the tick the event's time falls on

```rust
pub struct HitQuery { kind: PointerKind, at: TrackTime }
impl HitQuery { pub const fn at(kind: PointerKind, at: TrackTime) -> Self; }
impl From<PointerKind> for HitQuery { /* at = TrackTime::REST */ }
impl PipelineOwner { pub fn hit_test(&self, position, query: impl Into<HitQuery>, result) -> bool; }
trait RenderObject { fn hit_test_transform(&self, size: Size, at: TrackTime) -> Option<Matrix4>; }
```

The walk hands the query's time to each node's `hit_test_transform`, and a tracked
node answers `TransformLayer::sample`'s matrix for it: the function the painter
draws from. Where a raster thread draws the ticks the owner maps an event's time through the cadence
it stated last (`TrackCadence::tick_drawn_at`), so the hit test reads the tick drawn at that time and
not a time between two frames. Where the windows' frames draw them it reads the time of the last
frame that did: while the owner stands still, or a draw fails, the picture does not move, and an
event that waited meanwhile finds it so. Where frames alone move them it reads the time of the frame
settled as drawn last. A `PointerKind` alone converts to a query at rest, so a
caller that names no time keeps the answer it had.

A position outside an ancestor's box does not reach its children, tracked or not: a track moves a
node inside the boxes that contain it. Rows that went on by themselves since the last frame are not
reached either: their viewport keeps the hit (ADR-0639 §7).

### §5. A tick repaints the whole target, and a tracked transform is never culled

The motion of a track between two ticks is in no damage the owner sent, since the owner sent no
frame. A tick is drawn with `DamageRegion::Full(FullReason::TrackSampled)`, and so is a frame that
replaces a scene whose tracks moved. In the scene's geometry a tracked transform is followed by
`Link::Everywhere`: the bounds under it reach as far as its clips allow, so damage and culling
computed from the resting matrix never cut the moving subtree. A tracked layer is
`TransformMotion::Moving` (ADR-0425 §2) until its track settles and `TransformMotion::AtRest` from then on, so the
engine snaps it to the pixel grid only once it rests.

### §6. A track knows when it settles, and a retarget keeps value and velocity

`settles_at` is stored in the track, computed when it is built: for a spring, the first time from
which a bound of its displacement that only falls stays
within the rest distance the caller states, half a physical pixel for a translation; for a curve,
its start plus its duration. From `settles_at` on `evaluate` answers the target with zero
velocity, exactly. Both sides read the same number, so the UI side does not wait for a message to
know that a track rests.

`TrackSettled { frame, at }` is the raster side's report that the screen shows the scene's tracks at
rest, all but those that repeat without end: the stamp of the frame whose scene it is, and the tick
it was drawn at. The stamp matches
the report to what the owner sent, so an owner that has sent a later frame since can tell a
report of a scene it replaced. The
executor writes it into the slot's record when a tick or a frame draws the scene past the last settle
time of its tracks (`SceneVersion::tracks_rest_at`), whatever the slot showed before, once for each settle
time, since a render object may keep a settled track in its scenes. A track without end is left out of
that time: beside one a report would never come. A report for each track as it settles was built and
taken back: every one is a frame of the tree, and a wave of an `InkWell`, which nothing but the
raster side moved, took one midway as its fade-in ended. It wakes the owner, and `RasterSender::take_track_settled` takes the report once.
It travels the path a settlement does and adds no lock.

The report is made once and told to the nodes in view. The pipeline keeps its tick
(`SettledTracks`), and a node that a later scene brings back with a track settled by then is told
once that scene is applied: its settled track would else stay, and bound its layer by the whole
way of the motion. One that states another track still on its way waits for the report of that
one, so a press wave that has grown and now fades asks no frame of the tree.

`try_retarget(at, to)` starts the new track from the old one's value and velocity at `at`. A
spring is released with that velocity. A curve adds a carry term, `c · d · u(1 − u)²` for
progress `u` over duration `d`, where `c` is the old velocity less the curve's own at its start:
the sum starts at the old velocity, and the term vanishes with its slope at the end, so the
curve still arrives on time. A second term, `s · u²(1 − u)` with `s` the curve's own slope at its
end times the span, takes that slope away, so the value arrives with no velocity. The segments of
`flui-animation` have both terms, so a curve draws the same on either thread.

### Consequences

- Good, because the UI side and the raster side share no mutable state for an animation: a track
  crosses the thread inside an immutable scene version, which already crosses it.
- Good, because the hit test and the painter evaluate one function, `TransformLayer::sample`, so
  they cannot disagree about a time they are both given.
- Good, because a raster tick evaluates closed forms over a retained scene and allocates nothing.
- Good, because an interrupted spring or curve keeps its velocity.
- Bad, because the screen shows a tick a refresh or more after it was drawn, and the hit test
  maps an event to the tick drawn last at its time, not to the one on the screen then: the two differ
  by the track's velocity times the display latency.
- Bad, because `RasterBackend::render` and `RenderObject::hit_test_transform` each gained a
  parameter, which every implementation outside the workspace has to add.
- Neutral, because a tick's raster counters and GPU time are reported under the epoch of the frame
  it redraws.
- Neutral, because an animation whose value the application computes each frame (a controller
  driving a builder) stays on the UI thread; a track is for motion whose future is known when it
  starts.

### Confirmation

- The tests the Targets table names, each through the public API of its crate.
- `flui-layer` `motion_tracks`: the spring's three damping cases against the differential
  equation, the curve against its control points, every `TrackError`, a tracked layer's matrix and
  alpha, and `tracks_settle_at` across a patch.
- `flui-layer` `a_frame_shows_its_own_time_until_it_is_seen`, `flui-engine`
  `tracks::a_frame_shows_its_tracks_at_its_own_time_until_it_is_seen` and `flui-runtime`
  `a_frame_states_when_its_tracks_are_seen`: the time each picture shows (§3).
- `flui-runtime` `another_interval_restates_the_cadence`, `a_moving_track_is_told_of_another_display` and
  `tracks_on_their_way_ask_for_the_frame_that_tells_of_saved_energy`: the scene submitted again for another
  interval (§3). `flui-layer` `ticks_that_came_between_two_draws_of_a_moving_scene_are_passed_over` and
  `flui-engine` `tracks::a_tick_that_cannot_draw_ends_the_ticks`: the ticks counted.
- `flui-engine` `tracks::an_owner_draws_the_tracks_in_its_windows_frames` and `flui-app`
  `a_moving_track_is_drawn_once_in_each_frame_of_the_window`: the ticks of an owner that turns the
  executor itself. `flui-app` `tracks_that_could_not_be_drawn_move_on_with_the_next_frame`,
  `a_slide_in_a_window_that_hid_goes_on_once_it_is_seen` and
  `a_tick_cut_on_a_raster_thread_asks_its_window_for_a_frame`: the frame owed after a cut.
- `flui-engine` `tracks::a_frame_that_shows_its_tracks_at_rest_says_so`: the report of a scene that no
  tick saw settle (§6), and `tracks::a_track_that_rests_beside_an_endless_one_is_told_once`.
- `flui-widgets` `motion_tracks::a_track_that_settled_out_of_view_leaves_the_scene_once_it_is_shown`: the
  report a node missed (§6).
- `flui-layer` `a_repeating_track_is_even_however_long_it_runs`, and `flui-widgets`
  `motion::a_shimmer_sweeps_with_no_frame_of_the_tree` and
  `motion::a_shimmer_keeps_its_place_as_the_clock_changes_pace`: the motion without end (§1, §2).
- `flui-layer` `a_decoration_shows_what_the_tree_would`, `a_moving_decoration_stays_in_its_reach` and
  `a_decoration_sent_elsewhere_midway_keeps_its_place_and_speed`,
  `a_decoration_called_off_midway_switches_nothing_later`, `flui-engine`
  `a_tick_of_a_decoration_draws_what_a_full_frame_does`, and `flui-widgets`
  `moving_decoration::an_animated_decorated_box_states_its_motion_once`: a decoration in motion (§2).
- `flui-runtime` `a_press_finds_the_tracks_where_the_last_frame_drew_them` and
  `a_hover_ends_in_the_frame_that_moves_the_box_away`: the time a hit test reads (§4).
- `flui-engine` `tracks::a_tracked_scene_is_drawn_at_each_tick_with_no_frame_from_the_owner`
  (one draw per tick, a late turn, the settle report and its wake),
  `tracks::a_frame_is_sampled_only_with_a_track_and_a_cadence` and
  `tracks::a_tick_that_cannot_draw_ends_the_ticks` (hidden, resized, refused, panicked, each a cut).
- `RasterBackend::render` takes the sample time, so a backend that ignores a track does not
  compile without naming the parameter.

## Pros and cons of the options

### 1. Every animated frame on the UI thread

- Good, because there is one writer and one clock, and a hit test reads the tree the frame was
  built from.
- Bad, because an animation stops for as long as the UI thread is held: the defect this decision
  removes.

### 2. Raster-side animators that own the value

- Good, because it is proven at scale: Core Animation, Android and Chromium ship it.
- Bad, because the UI side holds a second value (the model layer, the view's property, the main
  thread's ticked copy) that agrees with the screen only by message: a hit test on the model
  misses a moving target, which is why UIKit disables interaction during an animation unless asked.
- Bad, because completion is a message, so the UI side learns late that an animation ended, and
  every cancel and retarget is a race between the two threads' views of the value.
- Bad, because the raster side keeps mutable per-node state apart from the scene, which ADR-0304
  made immutable there.

### 3. A value cell both threads share

- Good, because the UI side can read the value on screen without evaluating anything.
- Bad, because it is shared mutable state on the frame path, which ADR-0323 forbids without a
  named crossing, one cell per animated property.
- Bad, because the newest value is the wrong one for an event that happened a frame or two ago,
  and no reader can ask for another time.

### 4. A track as a pure function of time in the scene

- Good, because there is nothing to synchronise: the state of an animation is its description.
- Good, because any reader asks for any time: the painter for its tick, the hit test for the
  event's, a test for a time of its choosing.
- Bad, because only motion with a closed form fits: a track cannot follow a value computed by
  application code each frame.
- Bad, because the settle time must be derivable from the description, which rules out a spring
  whose target moves while it runs; such motion is a retarget per target.

### 5. Every draw of a version a function of time

- Good, because colour, clip, scroll offset and path morphs would run off the UI thread as well.
- Bad, because each property a track can drive needs its bounds over the track's range for damage
  and culling, and its entry in the recording cache's key; done for all at once it is a rewrite of
  the scene's geometry.
- Neutral, because option 4 is its first two channels, and each further channel is an addition to
  `flui_layer::track` and one layer.

## More information

- A spring's closed form and a settle time read from the description are what SwiftUI's `Spring`
  offers (`value(target:initialVelocity:time:)`, `settlingDuration`); FLUI's
  `flui_animation` springs integrate per tick on the UI thread and stay as they are.
- What the code does not build yet is in `docs/gaps.md` under this record's number.
- Mapping an event to the tick that is on the screen at its time, which a cadence that knows when its
  frame is seen allows, would remove the second "Bad" above.
