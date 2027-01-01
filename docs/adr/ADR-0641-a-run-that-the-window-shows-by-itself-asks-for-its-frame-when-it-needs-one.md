# ADR-0641: A run that the window shows by itself asks for its frame when it needs one

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0639](ADR-0639-a-run-of-a-scroll-states-the-way-ahead-of-it-and-the-raster-side-drives-it.md)
  (the path and the rows that show a run with no frame), [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (§3, the raster thread's cadence), [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  (what a host sleeps by), [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (a contact catches a run)

## Context and problem statement

A running `AnimationController` asks for a frame at every refresh. A list that coasts has one built, laid out and
painted 60 or 120 times a second, though the raster thread draws the content along the stated path by itself for a quarter
of a second after each of them (ADR-0639). Most of those frames change one offset and build no row.

When does a run that the window shows by itself need a frame of the tree, and who says so?

## Targets

| Target | Bar |
|---|---|
| Each refresh of a coast | the commands of an application that makes each frame, at the same device pixels; the last snap to the end, of less than a pixel, may come one refresh sooner |
| A freeze of 200 ms that begins at any moment of a sleep | does not stop the list where its rows were ready before |
| UI thread time of a whole coast at 120 Hz | at most half |
| A listener of the offset | hears each step, with nothing to turn on |

## Decision drivers

- An application sees no other offsets than before unless nobody is there to see them.
- The host keeps one list of what it wakes for.
- A frame for another reason costs no more than it did.

## Considered options

1. The run says when it wants its next tick, asked at the end of each frame.
2. The run is told after its frame that it may sleep.
3. A fixed lower rate for every frame of a coast.
4. The raster thread asks for a frame when it comes near the last row.

## Decision

Chosen option: 1, because the answer follows from what the last layout left, and is taken back by whatever changes that.

§1 **`TickDemand` tells when a run wants its tick.** An `AnimationController` may be given one; without it, and where it
answers `None`, the run wants the next frame as before. `AnimationRegistry::next_tick` folds the answers of a registry into
`NextTick`: never, at a time, with the next frame. The soonest wins, so an animation beside the run has its frames, and the
run is ticked in each of them.

§2 **The answer is taken down once a frame, at its end,** with nothing borrowed, since it may be an application's code, and
stands until the next frame or until an animation asks for one. So a run that wants each frame from some moment of a sleep
on has the frame that was waited for, and no question of a host runs foreign code. A time that is over is the next
frame, which the window paces (ADR-0353).

§3 **The time is a deadline that a frame serves,** in the one list of the runtime beside the retry of a dropped frame. The
host asks its window for a frame then, which the window gives at a refresh, so the frames of a coast keep the phase
of the display. A presentation that is hidden, whose sink is full or that waits to retry names none: what ends that state
has the next frame tick the run.

§4 **A scroll view answers from its track** (`ScrollTrack::next_frame_at`). It sleeps until 200 ms and a refresh before the
rows that are laid out end along the path, or the path does; the refresh is what the window may take to give the
frame. The path is 320 ms long for that, so the frames of a coast are a tenth of a second apart at most. Where the run comes
to rest within the path and its rows, the tree sleeps until it has, which is up to 320 ms. The 200 ms are the promise of
ADR-0639: an application that is busy for so long at any time stops no list. The reserve grows by the rule of its §3, so a
fast coast begins with a frame at each refresh, sleeps as soon as it has more than the 200 ms, and builds the same rows in
fewer frames, each of 200 px of them at most.

§5 **In a sleep the window is ahead of the tree from its first refresh on,** not from the second as where each frame may be
late (ADR-0639 §6). A press stops the list where that refresh shows it. A mouse that moves then is over what the viewport
keeps (ADR-0639 §7), which tells of no row (`HitTestResult::await_frame`), so hover stays as it is until the
refresh of the frame that the move asks for.

§6 **Who hears each step has each step.** A listener of `ScrollPosition::listenable`, and the anchors of an `AnchoredDrag`,
keep a frame at each refresh. What the framework hangs on a position for itself, the requests of a controller and the
bar whose thumb follows the track, listens by `ScrollPosition::listen_at_frames` and does not.

§7 **The easing of a wheel does not sleep.** A press catches every other run, so what is under it then does not matter; a
click during an easing is for a row (ADR-0639 §7), and a tree that has not laid the row out there cannot tell which.

### Consequences

- Good, because a coast of any scroll view that nobody listens to takes the UI thread a fifth to a third of the time at
  120 Hz: 2.4, 4.3 and 6.0 ms for the whole of it where it took 12.5, 16.6 and 20.1 ms, let go at 1000, 4000 and
  8000 px/s, in 61, 65 and 69 frames where it took 415, 498 and 540. At 60 Hz it is 2.0, 3.6 and 5.1 ms for 6.7, 9.5 and
  12.0 ms.
- Bad, because a frame that comes after a sleep builds what came due in it: the longest of a coast takes 97, 153 and
  198 µs at 120 Hz for 88, 128 and 161 µs, and 94, 173 and 211 µs at 60 Hz for 81, 142 and 213 µs.
- Good, because the same answer serves any run whose motion the window draws.
- Bad, because a position that two viewports read keeps the track of the one laid out last, so the other may reach its last
  row in a sleep. FLUI attaches one.
- Neutral, because hosts that draw on the UI thread state no path, so their runs want each frame.
- Bad, because an application that reads `ScrollController::offset` in a timer, with no listener, reads the offset of a frame
  up to a tenth of a second ago, and up to 320 ms ago while the run comes to rest. An input starts from what is shown (ADR-0639 §6).
- Bad, because rows come under a mouse that does not move, and a screen reader hears the offset, at the frames.
- Bad, because a path of 320 ms has rows up to a quarter farther ahead in the tree than one of 240 ms.

### Confirmation

- `crates/flui-widgets/tests/scroll_ahead/asleep.rs`: each refresh of a whole coast against an application that makes each
  frame; a freeze at each refresh of a sleep; listeners, a wheel, a press, a mouse and another run in a sleep.
- `crates/flui-runtime/tests/contracts/later_tick.rs`: what the host sleeps until, a time that is over, a demand taken
  back in a sleep.
- `crates/flui-animation/tests/contracts/next_tick.rs`: the fold over nested registries.
- The numbers: a whole coast over rows of four cells on a headless host, in a release build, before and after, by the clock;
  the wakes of the process that the frames left out cost are not in them.

## Pros and cons of the options

### 1. Asked after each frame

- Good, because one time is kept, and each frame replaces it: a withdrawn path or a shorter content comes with a frame.
- Bad, because a listener that comes in a sleep waits for the end of it.

### 2. Told after the frame

- Good, because a registry asks nobody.
- Bad, because the word comes after the run has asked for its next frame, and each way in which it may become false
  has to take it back.

### 3. A fixed lower rate

- Good, because nothing needs to know of rows.
- Bad, because a fast coast runs out of rows at it, and a slow one is served too often.

### 4. Asked for by the raster thread

- Good, because it knows what it shows.
- Bad, because the thread would have to be told of listeners, and its word is a message that comes late.
