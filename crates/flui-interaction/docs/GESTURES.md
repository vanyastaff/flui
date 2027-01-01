# Gesture Recognition Guide

How the recognizers in `flui_interaction::gesture` behave. Every position,
delta, scale, pressure and velocity field is `f64` (`Offset<f64>` for points);
times are `Instant`/`Duration`.

## Traits

Both extension traits are open and dyn-compatible. `GestureArenaMember`
provides `accept_gesture`, `reject_gesture`, `deadline() -> Option<Instant>`
and `poll_deadline(now)`. The arena reads its clock outside state borrows and
polls only armed, due deadlines.

`GestureRecognizer: GestureArenaMember` adds `add_pointer(&self,
PointerDispatch<'_>)`, `handle_event(&self, PointerDispatch<'_>)` and
`cancel(&self) -> CancelOutcome`. A heterogeneous collection can store
`Rc<dyn GestureRecognizer>` and upcast to the arena-member trait.

Built-in recognizers: `TapGestureRecognizer`, `DoubleTapGestureRecognizer`,
`LongPressGestureRecognizer`, `DragGestureRecognizer` (its `DragAxis` given to
`DragGestureRecognizer::builder`),
`ScaleGestureRecognizer`, `ForcePressGestureRecognizer`,
`MultiTapGestureRecognizer`, `MultiDragGestureRecognizer` and
`TapAndDragGestureRecognizer`.

## Construction

`builder(arena)` returns an unshared builder. Drag additionally takes its axis,
multi-tap its contact count, and multi-drag its axis. Configure callbacks and
`.settings(GestureSettings)` before `.build()`, which returns `Rc<Self>`.
Callbacks are immutable after construction and may capture `Rc` UI state.

Construction alone does not deliver input. For composed standalone use, create
`GestureBinding`, build recognizers with `binding.arena().clone()`, retain their
strong owners and attach them to `RecognizerSet`. An `InteractionLane` pointer
target dispatches to the set; supply that target in the binding's hit-test route.
The binding owns exact-contact closure, sweeping and cancellation after the
full route. Drive idle time by scheduling `binding.next_deadline()`, calling
`binding.tick_deadlines()` and draining deferred arena resolutions in the active
lane without waiting for a Move; flush pending motion on frames. Public event
constructors and a manual clock drive both terminal and idle delivery without
the `testing` feature.

Mounted recognizers acquire `flui_view::environment::GestureArenaScope::of(ctx)` during
lifecycle setup, retain their owners in state and attach through
`Listener::recognizer`. The presentation's `GestureBinding` supplies the shared
binding-driven arena and owns its routing and time progression. A private
`GestureArena::new()` is self-driven and cannot be installed as a presentation
scope. Reserve it for a private recognizer owner: close Down after admission,
poll deadlines and drain resolutions. Built-in recognizers finish exact
membership on terminal delivery; a later ID-only Up sweep can affect a new
contact admitted reentrantly by its predecessor's callback.

Callback detail payloads are `#[non_exhaustive]`: read their public fields or
use a destructuring pattern with `..`. Existing detail constructors support
authored payloads where consumers need them; recognizer-produced outputs do
not require consumers to construct an exhaustive struct literal. The
`trybuild_ui` family pins both rejected literals and supported constructors.

```rust
use flui_interaction::gesture::{GestureArena, TapGestureRecognizer};

let tap = TapGestureRecognizer::builder(GestureArena::new())
    .on_tap_down(|_| { /* contact */ })
    .on_tap_up(|_| { /* release, after the arena win */ })
    .on_tap(|_| { /* tap */ })
    .on_tap_cancel(|_| { /* cancelled */ })
    .build();
```

Tap also has `on_secondary_tap*` and `on_tertiary_tap*` per button
(`TapButton`).

## Recognizers

The descriptions below state observable recognition behavior; phase names are
only a shorthand for the corresponding state machine.

### Tap (`tap.rs`)

`Ready → Down` on pointer down. Up within slop fires `on_tap_up` and `on_tap`
once the recognizer wins the arena (the release is held in the sequence's `up` until
`accept_gesture`). Moving beyond the kind-specific slop goes to `Cancelled`.
Down callbacks receive `TapDownDetails`; Up and completed-tap callbacks receive
`TapUpDetails`. Move and cancellation callbacks receive `TapDetails`. Each
snapshot carries `global_position`, `local_position` and the admitted `kind`.
The same phase payloads apply to primary, secondary and auxiliary button
callbacks; choosing a callback family chooses the button. A press of a button
with no callback of its family is not admitted, so a recognizer that only
reports secondary clicks never joins, or delays, a primary contact's arena
(`a_tap_joins_only_contacts_of_buttons_it_reports`).

### Double tap (`double_tap.rs`)

Phases (`DoubleTapState`): `Ready`, `FirstDown`, `Waiting` and `SecondDown`. The
first up holds the first arena entry and waits.

- A second down within `double_tap_timeout()` and within `double_tap_slop()` of
  the first goes to `SecondDown`.
- A second down farther than `double_tap_slop()` is ignored: the first entry
  stays held and the phase stays `Waiting`.
- After the window expires, deadline polling releases the held entry (so a
  competing single tap can win), fires `on_double_tap_cancel`, and returns to
  `Ready`; a new contact then counts as a first tap.
- Movement beyond slop during `FirstDown` or `SecondDown` cancels.

Builder methods: `on_double_tap`, `on_double_tap_down`,
`on_double_tap_cancel`.

### Long press (`long_press.rs`, `LongPressPhase`)

`Ready → Possible` on down; `Possible → Started` when `long_press_timeout()`
elapses within slop; movement beyond slop before that cancels. Firing goes
through one deadline path, reached from frame polling or subsequent input.
It accepts the arena
entry before invoking `on_long_press` / `on_long_press_start`, so a competing
tap on the same region is already rejected when the callbacks run.

Builder methods: `on_long_press_down`, `on_long_press`,
`on_long_press_start`, `on_long_press_move_update`,
`on_long_press_up`, `on_long_press_end`, `on_long_press_cancel`.

| Callback | Payload |
|---|---|
| `on_long_press_down` | `LongPressDownDetails`: admitted root/local position and device kind |
| `on_long_press` | No argument; recognition notification |
| `on_long_press_start` | `LongPressStartDetails`: position at recognition and admitted kind |
| `on_long_press_move_update` | `LongPressMoveUpdateDetails`: current positions and displacement from Down in each space |
| `on_long_press_up` / `on_long_press_cancel` | `LongPressDetails`: latest positions and admitted kind |
| `on_long_press_end` | `LongPressEndDetails`: release positions, measured local velocity and admitted kind |

Move displacement uses logical units from the admitted Down, including movement
before recognition. It is not an incremental delta. Arithmetic overflow cancels
the contact without publishing non-finite displacement. End velocity uses the
admitted velocity estimator, measured history and the release event timestamp;
predicted samples do not contribute, and a stationary release tail yields zero.
Callbacks run outside state borrows and revalidate the exact contact after user
clock calls. A failed clock or end callback cannot strand the next contact.

Import these payloads from `flui_interaction::gesture`, or from `flui::interaction`
in an application. A callback argument annotation names the phase
payload (Down, Up or end). Destructure with `..`, since these payloads are
non-exhaustive.

```rust
use flui_interaction::gesture::{
    GestureArena, LongPressEndDetails, LongPressGestureRecognizer, LongPressMoveUpdateDetails,
    TapDownDetails, TapGestureRecognizer, TapUpDetails,
};

let arena = GestureArena::new();
let tap = TapGestureRecognizer::builder(arena.clone())
    .on_tap_down(|details: TapDownDetails| println!("Down at {:?}", details.local_position))
    .on_tap(|details: TapUpDetails| println!("Released at {:?}", details.local_position))
    .build();
let press = LongPressGestureRecognizer::builder(arena)
    .on_long_press_move_update(|details: LongPressMoveUpdateDetails| {
        println!("Moved {:?} from Down", details.local_offset_from_origin);
    })
    .on_long_press_end(|details: LongPressEndDetails| {
        println!("Release velocity {:?}", details.velocity);
    })
    .build();
```

### Drag (`drag.rs`)

A down tracks the contact. The drag starts when the recognizer
wins its pointer's arena; moving past `pan_slop_for(kind)` along the axis
claims the win while competitors remain. `DragStartBehavior::Start` (default)
reports the position at acceptance, `Down` the down position. Up or an accepted
Cancel ends the drag; rejection before acceptance fires `on_cancel`.

```text
pub enum DragAxis { Vertical, Horizontal, Free }

pub struct DragDownDetails   { global_position, local_position, kind }
pub struct DragStartDetails  { global_position, local_position, kind, timestamp: Instant }
pub struct DragUpdateDetails { global_position, local_position, delta, primary_delta: f64, kind }
pub struct DragEndDetails    { reason: GestureEndReason, velocity: Velocity,
                               global_position, local_position, primary_velocity: f64 }
```

`delta` and `primary_delta` are per update, not cumulative.
`DragEndDetails::reason` is `Completed` for pointer Up and `Cancelled` for an
accepted pointer Cancel; the measured velocity is kept in both cases
(ADR-0112). `DragEndDetails::fling_velocity()` is already the fling policy applied:
the measured velocity on the drag's axis, zero for a cancellation or a release
below `GestureSettings::min_fling_velocity`, and capped at
`max_fling_velocity`; a consumer uses it as is and does not compare it with the
minimum again. `DragEndDetails::velocity` stays the raw measurement.
Completed Up evaluates velocity at the terminal event's
time, so a stationary pause before release cannot publish an old fast fling.

### Scale (`scale.rs`, `ScalePhase`)

`Ready → Possible` when a second pointer goes down, which captures the
baseline (span, per-axis spans, focal point, rotation). `Possible → Started`
when any one of these holds (`should_accept`):

- `|span − initial_span| > span_slop_for(kind)`;
- the ratio `span / initial_span` crosses `scale_slop()` (5% by default);
- the focal point moved more than `pan_slop_for(kind)` (two-finger pan).

Calculations (`calculate_spans`, `calculate_rotation`):

- focal point: mean of the active pointer positions;
- span: mean distance from each pointer to the focal point (half the pointer
  distance for two pointers); horizontal and vertical spans use `|dx|` and `|dy|`;
- `scale = span / initial_span`, likewise per axis;
- rotation: the line angle between the two pointers (the mean angle about the
  focal point for more), minus the baseline angle.

Dropping below two pointers ends a started gesture. `ScaleEndDetails` carries
`focal_point`, `scale`, `rotation` and `velocity` (scale units per second).

The default `ScaleStartMode::Scale` requires two contacts. Choose
`ScaleStartMode::PanOrScale` explicitly for one-contact pan that continues as
contacts join or leave:

```rust
use flui_interaction::gesture::{GestureArena, ScaleGestureRecognizer};
use flui_interaction::gesture::ScaleStartMode;

let recognizer = ScaleGestureRecognizer::builder(GestureArena::new())
    .start_mode(ScaleStartMode::PanOrScale)
    .on_update(|details| {
        let local_motion = details.focal_point_delta;
        let global_focal = details.focal_point;
    })
    .build();
```

### Force press (`force_press.rs`, `ForcePressPhase`)

Mouse pressure and constant synthetic readings do not establish a pressure
sensor. A non-mouse contact must supply varying nonzero readings before force
recognition starts; non-finite readings are ignored. The recognizer starts at `start_pressure`
(`FORCE_PRESS_START_PRESSURE = 0.4`) and `Peaked` at `peak_pressure`
(`FORCE_PRESS_PEAK_PRESSURE = 0.85`); both are configurable with
`start_pressure` / `peak_pressure` on the builder. Dropping below the start pressure
from an active press, pointer Up, or movement beyond `hit_slop(kind)` ends a started
press; movement beyond slop while `Possible` rejects it silently.
`ForcePressDetails { global_position, local_position, pressure, max_pressure }`.

### Multi-tap (`multi_tap.rs`)

`builder(arena, n)` recognizes `n` simultaneous contacts that stay within slop and
are all released. Each contact is tracked by its own pointer identity
(`tests/multi_tap.rs`: `released_contacts_complete_once_in_either_order`,
`secondary_motion_uses_its_own_slop_origin`,
`unrelated_cancel_does_not_erase_the_pair`,
`tracked_cancel_allows_a_new_pair`).

### Trackpad pan-zoom (`pan_zoom.rs`)

`PointerEvent::PanZoom` carries the canonical `PanZoomEvent`. Its phase is
`Start`, `Update(PanZoomTransform)`, `End` or `Cancelled`. Pan offset, scale
and rotation in an Update are cumulative since Start; consumers subtract pan
and rotation or divide scales to derive one step. `PanZoomEvent` always reports
`PointerKind::Trackpad` and keeps its pointer identity, production time,
logical focal position and modifiers.

Native claims receive `PanZoomDispatch`: `local` contains checked receiving-plane
geometry and `global` retains the original source event. Local cumulative pan
uses a chord at the Update's current focal; scale and rotation remain unchanged
(see [HIT_TESTING.md](HIT_TESTING.md)). `ScaleGestureRecognizer::handle_pan_zoom`
drives the same immutable callbacks used for touch input.

With scale callbacks enabled, `GestureDetector` forwards Begin (`Start`) immediately:
an accepted Begin admits a dormant session and freezes its settings before
movement, without emitting callbacks or claiming the source. The first meaningful
Update starts recognition and selects the owner. A Begin refused while touch is
busy stays refused until its terminal event, even after the touch contact ends.
End or Cancelled also retires an unclaimed dormant session without callbacks.
`PanZoomDisposition::Admitted` distinguishes that dormant admission from
`Handled` recognition and `Ignored` refusal.
`GestureBinding` retains the selected owner until the source
ends or is cancelled; an enabled descendant cannot steal that session during
a rebuild. `InteractiveViewer` consumes these callbacks rather than retaining
a second native actor. Public rows
`viewer_native_session_reports_one_start_and_one_terminal`,
`viewer_repeated_native_start_retires_the_previous_generation` and
`viewer_native_owner_survives_descendant_enable_during_rebuild` pin this lifecycle.
`mounted_native_begin_retains_estimator_before_first_claim` and
`mounted_native_begin_refused_by_touch_cannot_claim_after_touch_terminal` pin
admission separately from recognition and recovery after a refused Begin.
An Update without Start is an independent compatibility step: the recognizer
emits start/update/end for that step instead of inventing a continuing source.

## GestureSettings (`settings.rs`)

| Accessor | Default (touch) |
|---|---|
| `touch_slop()` | 18.0 (`hit_slop(kind)` gives a mouse 1.0) |
| `pan_slop()` | 18.0 (`pan_slop_for(kind)` is per kind) |
| `scale_slop()` | 0.05 (a ratio) |
| `double_tap_slop()` | 100.0 |
| `double_tap_timeout()` | 300 ms |
| `long_press_timeout()` | 500 ms |
| `min_fling_velocity()` | 50.0 px/s |
| `max_fling_velocity()` | 8000.0 px/s |

The table is `GestureSettings::default()`, the platform-neutral touch preset.
`GestureSettings::preset(platform, kind)` gives a platform's values for a pointer
kind, falling back to the kind's `PointerClass` row and then the platform row
(ADR-0212); each row cites its sources. Observed long-press and double-tap/click
timings are floors that a shorter override cannot undercut.
Timing builders include `with_double_tap_timeout` and `with_long_press_timeout`.
Numeric builders such as `try_with_touch_slop`, `try_with_pan_slop` and
`try_with_fling_velocity` return `GestureSettingsError` for invalid ranges.
Each admitted contact freezes a settings snapshot for its complete sequence.

## Arena integration

A recognizer joins the arena from `add_pointer(dispatch)`. `ArenaMembership`
holds the exact allocation's weak identity, established with `Rc::new_cyclic`.
`PrimaryContact` combines membership with one admitted contact, its distinct
`ContactId`, frozen settings, deadline and slop checks. `begin` refuses an
already active contact rather than replacing it.
`GestureArena::add` returns a `GestureArenaEntry` whose `resolve`, `hold`,
`release` and `sweep` act on that one membership. The arena calls
`accept_gesture` / `reject_gesture` after releasing its own borrows.

Arena members, eager winners and pending notifications are weak. A callback
upgrades its participant only immediately before invocation; an owner released
by an earlier callback is skipped. Silent contact destruction queues exact
membership withdrawal for deferred resolution and never calls peers inline.

At runtime `GestureBinding` hit-tests on Down, calls `add_pointer` along the
route, closes the arena, sweeps on Up, and does not sweep on Cancel.

### Ownership and composition (ADR-0208)

One contact has one owner. Drag and scale join with a `MotionRole` and claim a
moving contact with `claim_motion(displacement)`; the arena decides between the
moving members on the displacement accumulated since Down: a channel leaf
(scale, `InteractiveViewer`) keeps it — a scale that needs two contacts only
once it holds two, so one finger beside it still pans — a pan yields to an axial drag whose axis
takes at least cos 45° of it, and the larger axial component wins, a tie going
to the innermost member. `GestureArena::with_pan_claim(PanClaim)` (the
`PanClaimRegion` widget) limits which axes outside axial drags may take from the
pans inside, as CSS `touch-action` does. A recognizer's `allowed_devices`
refuses other device kinds before any rule runs. An accepted drag starts once
its contact crosses its own slop.

`compose(GestureComposition::{Exclusive, RequireFailure})` returns two branch
handles, and a branch composes again. `sequenced()` returns a
`SequencedBranch`: build a hold (long press) with `hold()` and a successor
(drag) with `successor()`; once the hold wins, `hand_off(pointer)` gives the
contact to the successor. A composition whose waits on one path exceed the
handle's `max_resolution_delay` is refused with
`CompositionError::DelayCeilingExceeded`.

When a member that claimed a continuing contact wins, every route target but
the one feeding it receives one `Cancel { reason: CancelReason::Claimed }` and
nothing more of that contact.

## Velocity tracking (`gesture/velocity_tracker.rs`)

```rust
use web_time::Instant;
use flui_foundation::geometry::Offset;
use flui_interaction::gesture::{Velocity, VelocityTracker};
use flui_platform::input::pointer::PointerKind;

let mut tracker = VelocityTracker::with_kind(PointerKind::Touch);
let now = Instant::now();
tracker.add_position(now, Offset::ZERO);
let v: Velocity = tracker.velocity_at(now); // pixels_per_second: Offset<f64>
let estimate = tracker.estimate_at(now); // Option<VelocityEstimate>
```

A quadratic least-squares fit over at most 20 samples within a 100 ms horizon;
fewer than 3 samples gives no fit, and a pointer still for 40 ms reports zero.
Use `gesture::VelocityTracker::with_estimator(kind, estimator)` for a
different `gesture::VelocityEstimator`, or configure a recognizer through
`GestureSettings::with_velocity_estimator`. Drag, multi-drag, tap-and-drag, long-press and
scale capture this policy when their contact sequence begins. Defaults remain
least squares on every platform; selecting weighted recent intervals or impulse
integration is an authored policy rather than an OS preference. All algorithms
share the explicit sample-clock stop gate exposed by `estimate_at(now)`.

Owned `PointerMove` exposes current, coalesced and predicted samples separately.
Recognizers consume measured history in source order and never feed predictions
into velocity estimation. Device timestamps, including epoch zero, remain
valid `EventTime` values. Button changes are mid-contact state, not a second
Down; device-only events do not invent a pointer contact.

## Custom recognizers

Implement `GestureArenaMember` and `GestureRecognizer` directly. Construct the
recognizer with `Rc::new_cyclic`, pass its weak identity into
`ArenaMembership::new`, and use `PrimaryContact` when recognition tracks one
contact. A recognizer that wins a contact by its release, as a tap does, joins with
`ArenaMembership::winning_on_release`, so that a tap behind it shows no press
(ADR-0595). Multi-contact recognizers use membership for each independent pointer.
Measure with `dispatch.local` and report root coordinates from `dispatch.global`.

Keep strong ownership in widget state, and attach through
`Listener::recognizer` or `RecognizerSet`. Attachments hold weak identities.
`recognizer_when` / `attach_when` filter new Down admission only; they cannot
erase the Move/Up/Cancel tail of a contact admitted earlier. A custom
recognizer is the open extension point, with no parallel marker trait.

A mounted custom recognizer goes through `flui_widgets::RawGestureDetector`.
Its `GestureRecognizerFactory` builds the recognizer once in `create` from a
`RecognizerContext` (the scope's arena, gesture settings and writer) and
reconfigures the live one in `update(&recognizer)` on every rebuild that lists
a factory of the same type and key, so a rebuild in the middle of a contact
keeps the contact. A factory that leaves the list cancels its recognizer.
A package reaches all of this through `flui_sdk::interaction` and
`flui_sdk::widgets` without naming an internal crate;
`crates/flui-sdk/tests/surface/custom_recognizer.rs` is a recognizer written
that way
(`a_rebuild_mid_gesture_keeps_the_drag`).

Checklist for a new recognizer or a behavioral widget built on one:

- **Ownership.** Join through `ArenaMembership` or `PrimaryContact`; a member
  that moves joins `with_motion_role` and claims with `claim_motion`, so the
  ownership table above decides it. Restrict device kinds with
  `allowed_devices`, never by filtering events inside the recognizer.
- **Composition.** Waits go through `GestureComposition` or `sequenced()`, not
  a private timer, so the delay ceiling and observers see them.
- **Configuration.** One immutable value per rebuild applied by the factory's
  `update`; no `set_*` methods, and no borrow of the configuration held across
  a callback.
- **Settings.** Read `GestureSettings` for the contact's pointer kind at
  admission (`settings().snapshot_for(kind)`); no hard-coded slop or timeout.
- **Failure paths.** `cancel` reports `Cancelled` once and `Idle` after; a
  callback may drop the last owner or rebuild the detector.
- **Accessibility.** The widget's constructor takes a
  `flui_widgets::GestureAlternatives` whose commands are `Intent`s; its gesture
  performs the first through `GestureAlternatives::handle`, and the
  alternatives give it a custom action, its keys and a visible control or a
  context menu (ADR-0216). A row of the widget × input-path matrix runs
  `flui_testing::gesture_alternatives::assert_gesture_alternatives` over it.
- **Localization.** Command labels name their target ("Delete Alice") in the
  app's language; the labels the alternatives make themselves come from
  messages of `WidgetsMessages` with their parameters (ADR-0550), and controls mirror in RTL.
- **Slot and channel.** A gesture that conflicts with a built-in family takes
  a typed `GestureDetector` slot; one that moves content takes part in the
  nested-scroll channel instead of claiming the contact outright, with its
  row in the channel table.
- **Style.** Material and Cupertino add only thin style wrappers over the
  behavior.
- **Tests.** Through the public API: a mid-gesture rebuild, a configuration
  change through `update`, and removal, each failing with its production hunk
  reverted.

Explicit `cancel()` delivers cancellation once for an active sequence and
returns `Cancelled`, or `Idle` when there is none. It does not disable the
recognizer. `cancel_all` attempts every supplied recognizer before resuming the
first failure. Last-owner destruction withdraws contacts silently and retires
captures outside state borrows, preserving an incoming or previously caught
failure according to ADR-0281.

## Ownership and threading

Recognizers, the arena and their callbacks are owner-local (ADR-0027):
callbacks are `Rc<dyn Fn>` and may capture `Rc<Cell<_>>` state. Pointer
events, IDs and settings stay `Send + Sync` where they cross runtime
boundaries.

## See also

- [ARCHITECTURE.md](ARCHITECTURE.md)
- [HIT_TESTING.md](HIT_TESTING.md)
- [PERFORMANCE.md](PERFORMANCE.md)
