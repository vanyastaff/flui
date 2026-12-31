# ADR-0606: A line lit in parts moves by the ends of its parts, and one layer draws any picture that is a function of time

- **Status:** Accepted (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30 (§2: the parts of a level line have round ends)
- **Supersedes:** [ADR-0192](ADR-0192-accessible-loading-motion.md), for its rule that repeating controllers and
  their registry time the indicators; what they show without motion stands
- **Related:** [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (a motion is data the raster side reads; §2 lists what may move),
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  (what a configuration states)

## Context and problem statement

A progress indicator is on screen exactly while an application is busy. The arc of `ActivityIndicator` and the two
bars of an indeterminate `LinearProgressIndicator` are painted by the UI thread from an `AnimationController`: they stop
when that thread is held, and cost a frame of the tree at every refresh for as long as they are shown. Their whole
motion is known when it starts, but it is none of those a track carries: neither a transform nor an alpha nor a clip
makes an arc longer, and a `RepeatTrack` goes evenly from end to end, while these run, rest and run again within a round.

Which value carries a line that grows and shrinks to the raster side, and which layer draws it?

## Decision drivers

- A track holds no callback and no clock (ADR-0439 §1): what the raster side reads is data.
- A tick costs the raster side a few numbers, and draws the primitives the tree drew: an arc and rectangles, not a path.
- The picture at a time is the one the tree draws at that time, so an indicator does not change its look as it changes sides.
- A new moving picture should not be a new kind of layer: each touches a dozen matches in three crates.

## Considered options

1. A line as data: a figure, paints, and the ends of its lit parts as keys read by one repeating phase, drawn by the layer that
   draws a moving decoration.
2. A closure of the application, called by the raster side at each tick.
3. A flipbook: the picture recorded at many phases, one shown at each tick.
4. A stroke whose dash pattern moves, as SVG and CSS spinners are made.

## Decision

Chosen option: 1, because it is the only one that keeps both sides on one function of time at the cost of a few numbers.

**§1 One phase, and keys read by it.** `PhaseKeys` is a value over the phase of a round, `0.0..=1.0`: the value a round starts
at and up to 16 legs (one more where an even motion goes on past the last), each with the phase it ends at, the value it ends with and the `CubicBezier` it goes by. A leg to the
same value is a rest, and one that ends where it starts a jump. `PhaseKeys::value_at(phase)` is a pure function, and the keys
are shared by an `Arc`. The phase comes from one even `RepeatTrack` from 0 to 1, which stays as it is and `Copy`: keys inside
that track would have to be carried through what it does besides, ending, scaling and stepping, and each end of a line
would have a clock of its own.

`PhaseKeys::try_with_even(total)` adds an even motion of `total` a round. A leg by a cubic with an even motion added is
a cubic with the same time controls and its value controls moved along the line, so a leg keeps its controls in the unit of
its value and the sum is exact, also where the two cancel. The arc of an indicator turns evenly and jerks by a quarter four
times a round: one table of keys, not two.

**§2 A line lit in parts.** A `LitLine` holds
- a `LineFigure`: a level line from one point to another, or an arc of a circle from an angle all the way round;
- its lit parts, one or two, each a start and an end as `PhaseKeys` in shares of the figure, and perhaps a shift, one more
  `PhaseKeys` in the same shares, that every part is moved by. Two cubics with unlike time controls do not add up to a cubic, so an arc
  that grows by one curve while it turns by another is a part and a shift, and not a start and an end;
- the paint of the lit parts, a width and a colour with butt or round caps, and for a level line the colour of the rest and the
  length of the gap left at each lit part, in logical pixels.

A part whose end is not past its start draws nothing. A part of a level line is cut to the line, and one of a circle is at most a
round. The rest is what no part and no gap covers, a gap being no longer than its part. A level line is drawn as bars with round ends
that stay inside its two ends, and a circle as one arc: the primitives the tree draws. A line that runs right to left has its
points swapped.

**§3 One layer for a picture of time.** `PictureMotionLayer` takes the place of `DecorationMotionLayer`. It holds a
`MovingPicture`, the decoration of a box or a `LineTrack` (a `LitLine` and the `RepeatTrack` of its phase) at an origin,
and answers for either: `picture_at(at)`, `reach()`, `settles_at()` and `moves_between(from, to)`. The engine, the damage and
the audit ask the layer and do not know which it is. The old name is gone.

**§4 Who states it.** `CustomPaintContext::draw_moving_line` states a `LineTrack`. A widget that repeats has three pictures:
the track while `RepeatingMotion::track` gives one, `LitLine::paint_at` at the phase of the controller otherwise, and a
still one where motion is reduced or its ticker is off, which is its own to choose (ADR-0192): at phase 0 both bars of a linear indicator are
empty. The first two read one `LitLine`, so the keys are written once; `ActivityArc`, which the wavy indicator samples, answers from
the same keys.

### Consequences

- Good, because an indicator goes on while the UI thread is held, and shows for hours with no frame of the tree.
- Good, because the next moving picture is a variant of `MovingPicture`, in one crate.
- Bad, because a line that waves or a shape that turns into another is not a line lit in parts: the wavy indicators and the
  morphing one stay with the tree.
- Bad, because a tick records its picture into a list of its own, a few small allocations, as that of a decoration does; the target of
  ADR-0439 is none.
- Neutral, because a figure of any path is left out until something draws one: `Path::trim` would cut it.

### Confirmation

- `flui-layer`: keys against the curve of each leg, a rest, a jump, an even motion added and the seam between two rounds; every
  refusal; the picture of a line at the ends of its parts, the gaps and the rest; `reach()` holds `picture_at` over a round.
- `flui-widgets` and `flui-material`: an arc and a bar make no frame of the tree while its track runs, and show at each phase
  what the controller shows there, or the published motion.

## Pros and cons of the options

### 1. A line as data

- Good, because the raster side reads a few numbers a tick and the hit, damage and audit read the same.
- Bad, because each new figure is written into the layer crate.

### 2. A closure of the application

- Good, because it draws anything, the wavy indicators included.
- Bad, because foreign code on the raster thread holds every window when it is slow and takes the thread with it when it
  panics, and its reach is a promise nobody checks. ADR-0439 §1 refused it for tracks.

### 3. A flipbook

- Good, because it draws anything and calls nobody.
- Bad, because a round of six seconds at 120 Hz is 720 pictures, and fewer show as steps.

### 4. A moving dash

- Good, because a dash is a paint the engine has.
- Bad, because a dash becomes a path at each tick, where an arc is one instance, and the gaps of a Material track are not a pattern.

## More information

Compose's `ProgressIndicator.kt` is the source of both motions. Core Animation moves `strokeStart` and `strokeEnd` of a
`CAShapeLayer` in its render server, which is option 1 with one part:
<https://developer.apple.com/documentation/quartzcore/cashapelayer/strokestart>.
