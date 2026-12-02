# ADR-0410: The input lease owns the scroll or trackpad gesture under way, and the agent's device carries one at a time

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Supersedes:** [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) §9 only
  (its refusal of a trackpad gesture as `not_supported`, its list of what a sequence leaves held
  and a release lets go, and its list of what is refused whole before anything plays: a trackpad
  gesture plays, a scroll or trackpad gesture under way is held input, and a step the held input
  cannot take fails at its tick)
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §2 (held input has one owner on each path, and the tester plays what this record decides);
  [ADR-0217](ADR-0217-interaction-module-layers-and-pointer-assembly.md) §4 (a trackpad reaches a window as
  two streams: a two-finger pan is a phased `Scroll`, and `PanZoom` carries the scale and the
  rotation); [ADR-0238](ADR-0238-flui-driver-protocol.md) (the protocol whose
  `WheelAction::Scroll` gains a precision and a phase)
- **Sources:** `flutter/flutter@3.50.1`; `w3c/webdriver@af8e2d9b57fca20c6f1162b96f4fbbff3918997d`

## Context and problem statement

`input.inject` plays an `ActionSequence` into a window, and the window's input lease keeps what a
sequence leaves held for the next one (ADR-0288 §9). Two kinds of input are a stream with a first
and a last step, where the held input knew only contacts and keys:

| Fact | Evidence |
|------|----------|
| A window keeps one scroll latch and one pan-zoom session for a signal source, and the source is the device when the pointer reports one | `crates/flui-interaction/src/binding/mod.rs:211-224` (`SignalSource`) |
| A pointer's cancel withdraws the scroll latch and the pan-zoom session of its source | `crates/flui-interaction/src/binding/mod.rs:1501-1503`, `1536-1538` |
| Every pointer the agent lowers is of one device, `DeviceId::AGENT`, while each source name of a sequence is a contact of its own | ADR-0288 §9; `Contact::info` in `crates/flui-runtime/src/input_lowering.rs` |
| A trackpad gesture is a pan-zoom stream and a phased precise scroll, each begun by its first step and ended with the gesture | ADR-0217 §4 |
| Protocol 0.40 lets a wheel's scroll name its phase, so a sequence can send `Began` and stop | `WheelAction::Scroll` in `crates/flui-protocol/src/input.rs` |

A stream the window was told began and was never told ended leaves a latch, and for a precise
`Began` a contact in the gesture arena, until an idle sweep. A second source of the same device
replaces the first's latch or session with nothing said, and a cancel of any agent pointer
withdraws a gesture the held input still counts as begun.

Who owns a scroll or trackpad gesture between its first step and its last, and what happens to it
on each exit: a release, the lease's end, an act cut short, a host with no lease, another
source's gesture, a pointer's cancel?

## Decision drivers

- Accepted work is delivered or refused on every exit: a stream the window was told began is
  ended, cancelled or still owned, never forgotten.
- One owner for one piece of state. The lease's held input and the window's latch are two records
  of one gesture, and rules written on both disagree for some order of events.
- Identity agrees across the seam: the window keys a stream by device, so the side that names
  sources may not promise more streams than the device has.
- A test holds a gesture across two steps and plays the phases a device reports, momentum
  included, and the same sequence plays on a host with no agent.
- The protocol change stays additive.

## Considered options

1. A phase is passed on as written and nobody owns the gesture.
2. The lease's held input owns the gesture under way, and the agent's device carries one at a
   time.
3. Each source gets a device of its own, so the window's key tells two sources apart.
4. The plan refuses a sequence whose phases do not pair.

## Decision

Chosen option: 2, because it is the only one that gives every exit an owner without a second
device model, and it puts the limit where the window's own key already has it.

### §1. A trackpad source plays as the two streams a platform reports

`input.inject` lowers `InputSource::Trackpad` in `flui_runtime::input_lowering`: a pinch or a
rotation is a `PanZoomEvent` of the cumulative scale and rotation, and a pan is a precise
`ScrollEvent` with a phase, in pixels, in a wheel's terms. Each stream starts at the first step
of its kind and both end where the gesture does. A wheel's scroll carries the precision and the
phase its action names.

### §2. The held input owns the gesture under way

```rust
pub(crate) struct Contact {
    // The gesture a trackpad source began and has not ended.
    pub(crate) gesture: Option<TrackpadGesture>,
    // The precision of the scroll gesture a wheel source opened with a phase and has not closed.
    pub(crate) scrolling: Option<ScrollPrecision>,
    // The pointer's name, kind, position and buttons, as before.
}
```

A trackpad's `Begin` opens a gesture and its `End` closes it. A wheel's scroll whose phase is
`Ended`, `Cancelled` or `MomentumEnded` closes its scroll gesture, any other phase opens or
continues it, and a scroll with no phase is no gesture. `Contact::holds` is true for a button
down or a gesture under way, so every rule about held input covers a gesture: what a lease keeps
between sequences, what `input.release` counts, what a host with no lease refuses.

### §3. Every exit takes the gesture back or keeps it owned

| Exit | What happens |
|------|--------------|
| `input.release`, or the lease dropped | `Held::take_back_gesture`: each stream the window was told of is cancelled (a pan-zoom `Cancelled`, a phased scroll `Cancelled` with no delta), before the contacts are cancelled and the keys lifted; `Released::pointers` counts a gesture as one |
| A sequence ends with the gesture under way, through a lease | the lease keeps it, and a later sequence's step of the same source continues or closes it |
| The same, on a host with no lease (`input_lowering::host_input`) | refused whole, `LoweringError::LeftHeld`, a gesture counted among its pointers |
| A pointer's `Cancel` in a sequence, or a contact an act cut short cancels | the gesture under way is taken back ahead of the cancel, since the cancel withdraws it in the window |
| An act cut short that cancelled no contact | what the lease held before the act stays held, a gesture included |

### §4. The agent's device carries one such gesture at a time

`Held::one_stream` refuses a scroll, or a trackpad gesture's `Begin`, of one source while another
source's gesture is under way: `invalid_argument`, "the agent's device carries one scroll or
trackpad gesture at a time". The source that owns the gesture goes on with it.

### §5. What the held input cannot take fails at its tick

Whether a step fits is the held input's to say, since an earlier sequence may have begun the
gesture: a pinch, a rotation, a pan or an end with no gesture begun, a gesture begun inside
another, a pinch that takes the cumulative scale out of the positive finite numbers, and a
second gesture of §4 fail where they play. The answer is the failure's code with a `partial`
effect counting the ticks that went out. What those ticks pressed or began stays with the lease
of an `input.inject` until its release, and an act lets go of what it pressed
(`Held::let_go_since`). A
sequence the plan refuses (its bounds, a point out of range) is still refused whole.

### Consequences

- Good, because a gesture the window was told began has an owner on every exit, and a test that
  forgets to close one gets a cancel at its end or a typed refusal, not a latch left behind.
- Good, because a test opens a phase in one step, asserts, and closes it in a later one, and
  plays momentum as the phases a device reports.
- Bad, because a mouse wheel and a trackpad of one machine can scroll and pinch at once, and the
  agent cannot play that: it has one device. `docs/gaps.md` lists the second pointer device.
- Bad, because the refusal of §4 comes at play time, after earlier ticks went out, where a
  builder that knew the lease's state could refuse before anything played.
- Neutral, because `Released::pointers` now counts gestures with contacts; its name stays, since
  a rename is a protocol change for one word.

### Confirmation

Tests of `flui-runtime`, through its public agent and lowering API:

- `a_trackpad_gesture_lowers_into_a_pan_zoom_and_a_phased_scroll` and the wheel row of
  `each_kind_of_input_lowers_into_the_rows_a_platform_delivers` (§1);
- `a_trackpad_gesture_left_begun_is_the_leases_until_it_is_released` (§2);
- `a_release_takes_back_the_gesture_under_way_and_lets_go_the_latest_contact_first` and
  `an_act_cut_short_takes_back_the_scroll_gesture_its_lease_held_open` (§3);
- `the_agents_device_carries_one_scroll_or_trackpad_gesture_at_a_time`, whose rows also hold the
  `LeftHeld` refusal and the cancel that takes a gesture back (§3, §4);
- `an_injection_that_fails_part_of_the_way_says_how_far_it_got` (§5).

## Pros and cons of the options

### 1. A phase is passed on as written and nobody owns the gesture

- Good, because the lowering stays a map from one action to one event.
- Bad, because a release answers that nothing is held while the window keeps a latch and an arena
  contact, and the next scroll of any source joins that latch.
- Bad, because a host with no lease accepts a sequence it has nothing to end.

### 2. The held input owns the gesture, one at a time

- Good, because the state has one owner and each exit of §3 is a line of one type's code.
- Good, because the limit is the one the window's key already imposes, said as an error.
- Bad, because two sources cannot run their gestures at once.

Flutter's test pointer holds the same state on the pointer: `_isPanZoomActive`, with a start
asserted outside a gesture and an update and an end inside one
(`flutter/flutter@3.50.1` `packages/flutter_test/lib/src/test_pointer.dart:81-82`, `363-372`,
`397`, `421-423`). Its scroll has no phase (`:303-309`), so it has no scroll gesture to own.

### 3. A device per source

- Good, because two sources' gestures would not meet in the window.
- Bad, because `DeviceId::AGENT` is the one device reserved for injected input
  (ADR-0288 §9), and a device per source needs a range of agent devices every reader of
  that id learns.
- Bad, because it still needs an owner for each gesture: it answers §4 and none of §3.

### 4. The plan refuses unpaired phases

- Good, because the refusal comes before anything plays.
- Bad, because a gesture held across two sequences, which a lease exists to allow, cannot be
  written, and momentum after a pan arrives as a second sequence by design.
- Bad, because the plan needs no window and so cannot see what an earlier sequence began.

WebDriver's actions take this side by having nothing to pair: a wheel source has a pause and a
scroll of deltas over a duration, with no phase or precision, and `Release Actions` releases the
keys and pointer buttons that are down (`w3c/webdriver@af8e2d9b57fca20c6f1162b96f4fbbff3918997d`
`index.html:8063-8067`, `10118`, `10318-10360`). A scrollable that reads a phase or momentum
cannot be driven through it.

## More information

Revisit when a window keys a stream by more than its device (a second pointer device in the
tester, `docs/gaps.md`): §4's limit then moves from the agent's device to each device it plays.
