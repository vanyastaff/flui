# ADR-0648: A finger is drawn where it was five milliseconds before the frame

- **Status:** Implemented (2027-01-02)
- **Date:** 2027-01-02
- **Supersedes:** [ADR-0163](ADR-0163-presentation-owned-pointer-resampling.md) for the sampling of
  motion and for which policy an application starts with; the policy per presentation and the
  motion delivered before an observing input stand
- **Supersedes:** [ADR-0236](ADR-0236-display-snapshot-and-refresh-period.md) decision 6 and
  [ADR-0518](ADR-0518-on-a-machine-that-saves-energy-a-frame-is-shown-for-several-refreshes-and-the-host-tells-their-interval.md)
  §5, for the sampling window of a pointer only: nothing here reads the refresh period
- **Related:** [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md) (what moves by itself is a
  function of time too), [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (who
  owns the finger)
- **Sources:** `flutter/flutter@76aae2c packages/flutter/lib/src/gestures/binding.dart`; Chromium
  `ui/base/prediction/` (`linear_resampling.cc`, `resampling_scroll_predictor`);
  `hayai@04c9bb0`, `exact@f41f85b6 llp/1215`

## Context and problem statement

A touch screen reads the finger on its own clock and frames follow another. A list that follows the
newest reading is 1 ms behind the finger in one frame and 8 ms in the next, so it shakes under a
finger that moves evenly. Over a steady drag with small changes of speed, readings that arrive 2 to
6 ms late and 0.3 px of noise:

| Readings, frames | Newest reading: behind, unevenness of a step |
|---|---|
| 90 Hz, 120 Hz | 9.6 ms, 7.6 px |
| 125 Hz, 144 Hz | 8.1 ms, 5.5 px |
| 240 Hz, 120 Hz | 6.1 ms, 4.2 px |
| 120 Hz, 120 Hz in step | 8.3 ms, 0.4 px |

The opt-in policy of ADR-0163 evened the steps by drawing between two old readings, 22 ms behind at
120 Hz and 38 ms at 60 Hz, and it held back every move, recognition included. Nobody turns on a
policy that makes the finger lag, and Flutter leaves its own (38 ms) off. What does a frame draw under
a finger?

## Decision drivers

- The distance to the finger and the evenness of the steps both show; neither pays for the other.
- Recognition and velocity read what was measured, as early as it is there.
- A finger that rests is exactly where it was measured, and costs no frame.
- One rule for every digitizer and display: nothing is tuned to a rate.

## Considered options

1. The newest reading, as before by default.
2. Old readings interpolated (ADR-0163, Flutter).
3. Chromium's rule: a line through the two newest events, 5 ms before the frame, at most 8 ms or half
   their interval past the newest.
4. The path of the finger as a function of time, asked 5 ms before the frame.
5. The same, asked at the frame itself: no lag at all.

## Decision

Chosen option: 4.

### §1 The path

`ContactPath` (`flui_interaction::pointer`) keeps the latest 16 readings of one contact. Asked about a
moment among them it answers on the line between the two around it. Past the newest it continues at
the contact's speed, the least-squares line through the readings of 20 ms, for the time to the next
reading and 1 ms more, 12 ms at most; readings that span less than 2 ms tell no speed. When the next reading is overdue (one and a half intervals and
5 ms) the finger rests, and the answer is its newest reading. A reading older than the newest starts the path anew.

A frame asks about `ContactPath::AGE`, 5 ms, before its vsync. Most readings arrive within it, so the
answer is mostly measured. A frame more than 50 ms behind the newest reading is told by another clock,
and the answer is the newest reading.

### §2 What follows the frame, and what does not

Nothing is held back: every reading reaches the recognizers in the frame it arrived for. Slop, the
arena, velocity, force, the factors of a pinch and the time of an event read the measured values. Only
the position an accepted drag, multi-drag, tap-and-drag or the focal point of a scale publishes is the
one of the frame: `PointerMove::frame_position`. A One Euro tuning, where one is selected, replaces it.

A frame with no new reading sends the last move again with its new position
(`PointerMove::repeated_at`), to the recognizers that answer `GestureRecognizer::follows_frames` and
to nobody else. Observers, `Listener`, routes of the pointer router and the velocity tracker hear a
reading once. While the published position is not the measured one the window asks for frames; once it
is, none. A contact that ends is first put at its measured position, so the deltas of a free drag add up to
the way of the finger.

### §3 A drag along an axis does not go back by itself

A guess past a finger that stops is taken back by the next frame. Where a movement is bounded that is no
return: a list at its end has dropped the step forward and would hear the step back, and a header that
reads the direction of the scroll would hear a turn. So the delta of a drag along one axis never goes
against the finger: the difference waits, and the next movement takes it in, or the turn of the finger,
which is 1 px measured the other way. Up to the place where the finger turned the frames, which are behind
it, still go the old way, since the finger was measured there. A list that stops stays the few pixels
ahead, and so does the sum of the deltas when the finger lifts. Chromium's scroll does the same. The
positions of the update stay those of the finger, and a free drag, whose box has to end under the
finger, steps back. One that is stopped at an end keeps the way it refused, as the thumb of a scrollbar
does: it leaves the end when the finger is back at it.

### §4 Which contacts

Touch alone. The pointer of a mouse or a pen is on the screen, drawn by the system at its newest
reading, and what it drags has to stay under it.

### §5 The default

An application starts with `PointerResampling::FrameAligned`; `AppConfig::pointer_resampling` turns it
off. A presentation built by hand, a headless one included, keeps `Disabled`, where a test that sends a
position gets that position.

### Consequences

- Good, because the finger is drawn 5.0 ms behind at each of seven pairs of rates from 60 to 1000 Hz,
  with steps uneven by less than a pixel.
- Good, because a frame costs about what one callback does, and the queue that held events, its
  batches and its rules for a failed observer are gone.
- Bad, because a finger that stops dead is passed for a frame or two: under 4 px after a natural reach
  of 2700 px a second at 120 Hz, about 14 px when 1500 px a second end within one reading. Chromium's
  rule passes it by less than half of that and is 5.6 ms behind with steps three times as uneven.
- Neutral, because the scale and rotation of a pinch are measured factors and do not follow the frame.
- Neutral, because the numbers are those of a model: no touch screen has been filmed
  ([gaps](../gaps.md#pointer-and-keyboard-gaps)).

### Confirmation

`crates/flui-interaction/tests/followed_contacts.rs`:
`a_moving_finger_is_drawn_at_one_age_whatever_the_rates` holds the lag and the evenness,
`a_finger_that_stops_is_passed_by_a_few_pixels_at_most` the price,
`every_gesture_with_a_position_follows_the_frame_and_comes_to_rest` and its neighbours §2 and §4, `an_axis_drag_goes_back_with_the_finger_alone`,
`a_finger_that_turns_just_before_it_lifts_loses_no_way`,
`a_thumb_dragged_to_its_end_stays_there_when_the_finger_stops` (`crates/flui-widgets/tests/scrollbar.rs`) and
`a_list_dragged_to_its_end_stays_there_when_the_finger_stops` (`crates/flui-widgets/tests/scroll.rs`) §3.
`a_finger_is_drawn_at_the_time_of_the_vsync` (`crates/flui-runtime/tests/contracts/display_timing.rs`)
holds the time a frame asks about, `a_listener_hears_each_frames_reading_once`
(`crates/flui-widgets/tests/listener.rs`) that an application hears readings only.

## Pros and cons of the options

### 1. The newest reading

- Good, because it is never past the finger.
- Bad, because its lag depends on how the two clocks stand, and shakes where they drift.

### 2. Old readings interpolated

- Good, because every drawn position was measured.
- Bad, because the lag is two frames and more, which a finger feels at once.

### 3. Two newest events, as in Chromium

- Good, because it keeps two events and no more.
- Bad, because the noise of two readings is the noise of the speed, and the cap of half an interval ends
  the line before the next reading arrives: 2.5 px uneven at 120 Hz.

### 5. Asked at the frame itself

- Good, because nothing lags.
- Bad, because every frame is a guess: over 20 px past a finger that stops.
