# ADR-0410: The agent's device owns the scroll or trackpad gesture under way, one at a time in a window

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Supersedes:** [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) §9, three
  clauses only: its refusal of a trackpad gesture as `not_supported`, its list of what a sequence
  leaves held and a release lets go, and its list of what is refused whole before anything
  plays. §1 to §5 below state the rule that replaces them.
- **Superseded-by:** [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  where it lets a window give more than one lease that holds input only: a window gives one
  driver lease, and an observer's lease holds no input.
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §2 (held input has one owner on each path, and the tester plays what this record decides);
  [ADR-0217](ADR-0217-interaction-module-layers-and-pointer-assembly.md) §4 (a trackpad reaches a window as
  two streams: a two-finger pan is a phased `Scroll`, and `PanZoom` carries the scale and the
  rotation); [ADR-0238](ADR-0238-flui-driver-protocol.md) (the protocol whose
  `WheelAction::Scroll` gains a precision and a phase, and whose `Released` gains `gestures`)
- **Sources:** `flutter/flutter@3.50.1`; `w3c/webdriver@af8e2d9b57fca20c6f1162b96f4fbbff3918997d`

## Context and problem statement

`input.inject` plays an `ActionSequence` into a window, and the window's driver lease keeps what a
sequence leaves held for the next one (ADR-0288 §9, ADR-0421 §1). A window admits one driver lease
(`AgentWindow::lease`), so the next one finds nothing the last held. Two kinds of input are a stream
with a first and a last step, where the held input knew only contacts and keys:

| Fact | Evidence |
|------|----------|
| A window keeps one scroll latch and one pan-zoom session for a signal source, and the source is the device when the pointer reports one | `crates/flui-interaction/src/binding/mod.rs:211-224` (`SignalSource`) |
| A pointer's cancel withdraws the scroll latch and the pan-zoom session of its source | `crates/flui-interaction/src/binding/mod.rs:1499-1504` |
| A window ends its record of a scroll gesture without the device: a phased latch idle past `GestureSettings::phased_latch_idle`, focus lost, a pause | `ScrollSequences::prepare` in `crates/flui-interaction/src/binding/scroll_sequences.rs`; `cancel_active_pointers` and `cancel_all_pointer_sequences` in `binding/mod.rs` |
| A `Began` or a `MomentumBegan` replaces a live latch of its source | `ScrollSequences::prepare` |
| The momentum of a pan a recognizer took is dropped by pairing the two through the source's key | `ScrollSequences::drops_momentum`; `a_trackpad_pan_and_its_momentum_never_pull` plays the pan as a trackpad source and its momentum as a wheel source |
| Every pointer the agent lowers is of one device, `DeviceId::AGENT`, whichever lease asked, while each source name of a sequence is a contact of its own | ADR-0288 §9; `Contact::info` in `crates/flui-runtime/src/input_lowering.rs` |
| A trackpad gesture is a pan-zoom stream and a phased precise scroll, each begun by its first step and ended with the gesture | ADR-0217 §4 |
| Protocol 0.40 lets a wheel's scroll name its phase, so a sequence can send `Began` and stop | `WheelAction::Scroll` in `crates/flui-protocol/src/input.rs` |

A stream the window was told began and was never told ended leaves a latch, and for a precise
`Began` a contact in the gesture arena, until an idle sweep. A second source of the same device
replaces the first's latch or session with nothing said, and a
cancel of any agent pointer withdraws a gesture its beginner still counts as begun.

Who owns a scroll or trackpad gesture between its first step and its last, and what happens to it
on each exit: a release, the lease's end, an act cut short, a host with no lease, another
source's gesture, the next lease's release, the window's own end of its record?

## Decision drivers

- Accepted work is delivered or refused on every exit: a stream the window was told began is
  ended, cancelled or still owned, never forgotten.
- One owner for one piece of state, where the state is: the window keeps the latch and the
  session by device, so a record of the gesture kept by each source or each lease is several
  records of one thing, and their rules disagree for some order of events.
- Identity agrees across the seam: the side that names sources may not promise more streams than
  the device has, and a pan pairs with its momentum, which arrives from a second source name,
  through the device.
- A test holds a gesture across two steps and plays the phases a device reports, momentum
  included, and the same sequence plays on a host with no agent.
- The protocol change stays additive.

## Considered options

1. A phase is passed on as written and nobody owns the gesture.
2. Each lease's held input owns the gestures its sources began.
3. The agent's device in a window owns the gesture under way, one at a time across sources and
   leases.
4. Each source gets a device of its own, or none, so the window's key tells two sources apart.
5. The plan refuses a sequence whose phases do not pair.
6. With any owner: the sequence is stepped over a copy of the held state when its job starts,
   and refused whole where a step would fail.

## Decision

Chosen option: 3, because the window keys the latch and the session by device, so the device is
the one place where a rule about them holds for every source and every lease, and every exit
then has one owner to ask. Option 6 is no rival of it but an addition this record leaves
unbuilt (`docs/gaps.md`).

### §1. A trackpad source plays as the two streams a platform reports

`input.inject` lowers `InputSource::Trackpad` in `flui_runtime::input_lowering`: a pinch or a
rotation is a `PanZoomEvent` of the cumulative scale and rotation, and a pan is a precise
`ScrollEvent` with a phase, in pixels, in a wheel's terms. Each stream starts at the first step
of its kind and both end where the gesture does. A wheel's scroll carries the precision and the
phase its action names. Neither asks what input the window's platform reports: the agent plays
them into any window, as it plays every other source.

### §2. The agent's device owns the gesture under way

```rust
/// The agent's one device in a window, `DeviceId::AGENT`.
pub(crate) struct AgentDevice {
    /// How many pointer ids it has handed out.
    pointers: u64,
    /// The scroll or trackpad gesture it began and has not ended.
    under_way: Option<UnderWay>,
}

struct UnderWay {
    /// The pointer of the source that began it.
    pointer: PointerSource,
    at: PointerPosition,
    streams: Streams,
}

enum Streams {
    /// Which of a trackpad gesture's two streams the window was told of.
    Trackpad(TrackpadGesture),
    /// The scroll gesture a wheel's phase opened, of the precision its scrolls carry.
    Wheel(ScrollPrecision),
}
```

The agent keeps one `AgentDevice` for each window, which the window's leases share
(`AgentInput`), and `input_lowering::host_input` keeps one for the sequence it plays. A lease's
`PressedInput` keeps its contacts and keys as before and no gesture.

A trackpad's `Begin` opens a gesture and its `End` closes it; the lowering makes the phases of
its two streams, so it keeps their order. A wheel's phases are its device's report and are
passed on as written: a phase of `Ended`, `Cancelled` or `MomentumEnded` closes the scroll
gesture, any other opens one or goes on with it (a `Began` inside the source's own gesture
restarts it in the window, as a device's would), and a scroll with no phase is no gesture. The
momentum after a trackpad's pan is a wheel source's `MomentumBegan` to `MomentumEnded`, a second
gesture of the same device, which is what lets the window pair it with the pan.

The gesture is the device's side of it: what the device began and has not ended. The window may
end its own record first (the last three rows of §3), as it does under a platform's trackpad
whose fingers are still down.

### §3. Every exit takes the gesture back or keeps it owned

| Exit | What happens |
|------|--------------|
| A step of its source ends it | the device has none under way |
| A sequence ends with the gesture under way, through a lease | it stays the device's, and a later sequence's step of the same source goes on with it or closes it |
| The same, on a host with no lease (`host_input`) | refused whole, `LoweringError::LeftHeld`, which counts `gestures` beside `pointers` and `keys` |
| `input.release`, or the end, of the lease whose source began it | `AgentDevice::take_back`: each stream the window was told of is cancelled (a pan-zoom `Cancelled`, a phased scroll `Cancelled` with no delta), before the lease's contacts are cancelled and its keys lifted; `ReleasedInput::gestures` is 1 |
| A release of the next driver lease, after the end of the one whose source began it | the gesture was taken back at that end; `ReleasedInput::gestures` is 0 |
| A pointer's cancel by the window's driver lease, each of a contact held down: a `Cancel` in a sequence, a release, an act cut short | the gesture is taken back ahead of the cancel, since the cancel withdraws it in the window; a release counts it |
| An act cut short that cancelled no contact | the gesture stays |
| The window ends its own record: a latch idle past its time, focus lost, a pause | the gesture stays under way in the device. Its source's next step is passed on, another source is still refused (§4), and a release cancels it as above |

### §4. The device carries one such gesture at a time

`AgentDevice::free_for` refuses a scroll, or any step of a trackpad gesture, of one source while
another source's gesture is under way: `invalid_argument`,
"the agent's device carries one scroll or trackpad gesture at a time". The source that began
the gesture goes on with it.

### §5. What the held input cannot take fails at its tick

Whether a step fits is the held state's to say, since an earlier sequence may have begun the
gesture: a pinch, a rotation, a pan or an end with no gesture begun, a trackpad gesture begun
inside another, a pinch that takes the cumulative scale out of the positive finite numbers, and
another source's step of §4 fail where they play. A step that fails leaves the held state as it
found it, the name of a source it would have registered included. The answer is the failure's
code with a `partial` effect counting the ticks that went out in full, whenever an event of the
sequence reached the window: a first tick that sent an input ahead of the one that stopped it
answers a partial effect of no ticks, and a sequence that sent nothing answers the failure
alone. What the sequence pressed or
began stays held after an `input.inject` until a release, and an act lets go of what it pressed
(`PressedInput::let_go_since`). A sequence the plan refuses (its bounds, a point out of range) is still
refused whole.

### Consequences

- Good, because a gesture the window was told began has one owner on every exit, with two
  successive leases as with one, and a test that forgets to close one gets a cancel at its end or a typed
  refusal, not a latch left behind.
- Good, because a test opens a phase in one step, asserts, and closes it in a later one, and
  plays momentum as the phases a device reports.
- Good, because `Released` says what was taken back in its own field, added to a
  `#[non_exhaustive]` struct, and `pointers` keeps counting contacts alone.
- Bad, because a mouse wheel and a trackpad of one machine can scroll and pinch at once, and the
  agent cannot play that: it has one device. `docs/gaps.md` lists the second pointer device.
- Bad, because the refusals of §4 and §5 come at play time, after earlier ticks went out, until
  option 6 is built.
- Bad, because the device and the window can disagree after the window ended its record alone:
  a test that pumps its clock past the idle time with a gesture open goes on with a `Changed`
  the window latches anew with no `Began`. A platform's device does the same, and the test that
  wants the window's order closes the gesture and begins another.
- Neutral, because a tester's `Trackpad` builder always ends the gesture it begins, so a
  trackpad gesture held between sequences is a raw `input.inject` client's or a driver
  scenario's; `Wheel::in_phase` is the tester's way to leave a scroll gesture open.

### Confirmation

Tests of `flui-runtime`, through its public agent and lowering API:

- `a_trackpad_gesture_lowers_into_a_pan_zoom_and_a_phased_scroll` and the wheel rows of
  `each_kind_of_input_lowers_into_the_rows_a_platform_delivers`, whose phased row ends with the
  `MomentumEnded` that closes its gesture (§1, §2);
- `a_trackpad_gesture_left_begun_stays_under_way_until_its_lease_releases` (§2, §3);
- `the_agents_device_carries_one_scroll_or_trackpad_gesture_at_a_time`, whose rows hold the
  `LeftHeld` refusal, the `Ended` and the `Cancelled` that close a wheel's gesture, a wheel's `Began` inside
  its own gesture, the cancel that takes a gesture back, and the reason another source's step
  gets (§2, §3, §4);
- `the_agents_device_carries_one_gesture_across_the_leases_of_a_window` (§2 to §4 across two
  leases in turn: the refusal, the end that takes the gesture back, what the next release counts);
- `a_release_takes_back_the_gesture_under_way_and_lets_go_the_latest_contact_first`,
  `an_act_cut_short_keeps_what_its_lease_held_before_it` and
  `an_act_cut_short_takes_back_the_scroll_gesture_left_under_way` (§3);
- `a_gesture_under_way_outlasts_the_windows_idle_latch` (§3's last row, and the lease's drop);
- `an_injection_that_fails_part_of_the_way_says_how_far_it_got` (§5).

`an_unobserved_gesture_left_holding_a_key_is_refused` of `flui-testing` holds the `LeftHeld`
refusal through the tester.

## Pros and cons of the options

### 1. A phase is passed on as written and nobody owns the gesture

- Good, because the lowering stays a map from one action to one event.
- Bad, because a release answers that nothing is held while the window keeps a latch and an arena
  contact, and the next scroll of any source joins that latch.
- Bad, because a host with no lease accepts a sequence it has nothing to end.

### 2. Each lease's held input owns the gestures its sources began

- Good, because the gesture sits beside the contact that began it, and what a lease keeps, what
  a release counts and what a host with no lease refuses are one predicate over one list.
- Bad, because the limit of §4 is then checked inside one lease, and a second lease of the
  window replaces the first's latch with nothing said: the replacement the limit exists to
  refuse.
- Bad, because a cancel by one lease withdraws the gesture in the window while the other lease
  still counts it, and that lease's release then cancels and reports a gesture that is gone.

### 3. The agent's device owns it, one at a time

- Good, because the record has the window's own key, so one check covers every source and
  lease and one take-back serves every cancel.
- Good, because a pan and its momentum stay one device's, which is how the window pairs them.
- Bad, because two sources cannot run their gestures at once.
- Bad, because the device's record follows the device, not the window's lapse or drain.

Flutter's test pointer keeps the same state on the injecting side: `_isPanZoomActive`, with a
start asserted outside a gesture and an update and an end inside one (`flutter/flutter@3.50.1`
`packages/flutter_test/lib/src/test_pointer.dart:81-82`, `363-372`, `397`, `421-423`). That is
evidence for §2 and for a trackpad's order, not for §4: its scroll has no phase (`:303-309`), so
it has no scroll gesture to own, and each test pointer is a device of its own.

### 4. A device per source, or none

- Good, because two sources' gestures would not meet in the window.
- Bad, because a pan and its momentum come from two source names, and the window drops the
  momentum of a pan a recognizer took by the key the two share (`ScrollSequences::drops_momentum`):
  with a key for each source that momentum reaches the scrollable.
- Bad, because it still needs an owner for each gesture: it answers §4 and none of §3.

A pointer that reports no device is keyed by its contact (`SignalSource`), which has the same
two cons.

### 5. The plan refuses unpaired phases

- Good, because the refusal comes before anything plays.
- Bad, because a gesture held across two sequences, which a lease exists to allow, cannot be
  written, and momentum after a pan arrives as a second source by design.
- Bad, because the plan needs no window and so cannot see what an earlier sequence began.

WebDriver's actions take this side by having nothing to pair: a wheel source has a pause and a
scroll of deltas over a duration, with no phase or precision, and `Release Actions` releases the
keys and pointer buttons that are down (`w3c/webdriver@af8e2d9b57fca20c6f1162b96f4fbbff3918997d`
`index.html:8063-8067`, `10118`, `10318-10360`). A scrollable that reads a phase or momentum
cannot be driven through it.

### 6. A dry run over a copy of the held state when the job starts

- Good, because every failure of §4 and §5 that the state at the job's start decides is refused
  whole, before a tick goes out: `PressedInput::step` reads only the held state, the device, the step
  and a time, and a window plays one injection at a time.
- Bad, because the copy is a lease's contacts, a `String` each, and the device, made for every
  injection.
- Bad, because it does not retire §5: another lease's release or drop between two ticks takes
  the gesture back, and the step that follows fails at its tick as before.
- Neutral, because it changes what `partial` means for one lease (a promise that ran out, and
  little else), which the callers of `input.inject` and the acts would be told of together.

## More information

Revisit when a window keys a stream by more than its device (a second pointer device in the
tester, `docs/gaps.md`): §4's limit then moves from the agent's one device to each device it
plays, and an `AgentDevice` is kept for each.
