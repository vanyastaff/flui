# ADR-0415: Motion in logical pixels rests within half a device pixel of the presentation it animates on

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-07
- **Supersedes:** [ADR-0155](ADR-0155-ballistic-rest-tolerance-from-device-pixel-ratio.md),
  [ADR-0186](ADR-0186-typed-animation-rest-thresholds.md) and
  [ADR-0200](ADR-0200-dynamics-derived-rest-velocity.md), each whole: §1 states the whole rule for
  rest that the three and their partial supersessions split, with the clauses this record changes
  named there
- **Related:** [ADR-0198](ADR-0198-typed-animation-admission-errors.md) (the admission error a
  refused distance returns, unchanged), [ADR-0189](ADR-0189-coordinated-property-motion-admission.md)
  (coordinated admission), [ADR-0209](ADR-0209-nested-scroll-connection.md)
  (a nested fling's tolerance is taken at release), [ADR-0382](ADR-0382-a-presentation-drives-its-animation-registry-through-a-registry-driver.md)
  (the presentation's `AnimationRegistryDriver` owns its `AnimationRegistry`)
- **Sources:** `flutter/flutter@3.50.1` `packages/flutter/lib/src/widgets/scroll_physics.dart:462-468`
  and `packages/flutter/lib/src/physics/tolerance.dart:15-23`; `androidx/androidx` branch
  `androidx-main` as read on 2026-12-07,
  `compose/animation/animation-core/src/commonMain/kotlin/androidx/compose/animation/core/VisibilityThresholds.kt:32-58`

## Context and problem statement

Three records decide when motion is at rest, and they disagree for logical pixels:

| Motion | Rest distance | At a ratio of 3 | Record |
|---|---|---|---|
| A scroll fling, page snap, overscroll spring | half a device pixel, `0.5 / ratio` logical px | 0.167 | ADR-0155, ADR-0200 |
| A spring on an `Offset`, `Size`, `Rect` or `EdgeInsets` | 0.01 logical px on every display | 0.01 | ADR-0186 |
| A spring on an `f64` that is a length (`AnimatedContainer`'s width and height, `AnimatedPositioned`'s six lengths) | 0.001 "units" | 0.001 | ADR-0186 |

A spring that rests finer than any pixel keeps the presentation drawing frames that change no
pixel. Against half a device pixel, 0.01 is 17 times finer at a ratio of 3 and 50 times at 1, and
a critically damped spring needs about `ln(17) ≈ 2.8` more time constants to close that gap (about
13 frames at 60 Hz for a 500 ms spring). An `f64` length at 0.001 is 500 times finer at a ratio
of 1. ADR-0186 calls its distances "conservative type defaults, not a device-pixel visibility
guarantee", and its converter has no way to say a component is a length: `rest_thresholds()`
returns numbers in "the component's own units", and an `f64` cannot tell a width from an opacity.

The ratio also has readers that do not agree. The scroll physics read
`PipelineOwner::device_pixel_ratio` through the pipeline's `RefCell` and fall back to 1.0 while a
frame holds it (`crates/flui-widgets/src/scroll/nested/plane.rs`), so a fling released during
layout rests at half a logical pixel on a ratio-3 display. `ScrollNotification`'s metrics carry
1.0 on every display. Half a device pixel is written in more than one place:
`Tolerance::for_device_pixel_ratio` in `crates/flui-animation/src/simulation.rs` and `rest_slop`
in `crates/flui-widgets/src/scroll/scroll_physics.rs`.

Which one rule decides rest for motion in logical pixels, how does a converter say which of its
components are lengths, where does the ratio come from, and what happens when it changes while a
value moves?

## Decision drivers

- What a user can see is a device pixel. A rest the display cannot show costs frames, a wakeup
  and a scheduler that does not idle.
- One owner for the ratio: the presentation.
- Rules are types: a converter states the unit of each rest distance, so a length cannot be given
  a unitless distance by accident, and an out-of-range ratio cannot reach the arithmetic.
- Sampling and ratio changes run no converter code, and a tick has no refusal path, so nothing a
  tick does may fail.
- A window moved to another monitor changes the ratio while values move.
- Every owner of an `AnimatedValue` (implicit animations, `AnimatedAlign`, `AnimatedSize`'s render
  object, the Material indicators) follows the ratio with no code of its own.

## Considered options

1. Keep the distances of ADR-0186 and record why they differ from the fling.
2. `rest_thresholds(ratio: DevicePixelRatio)`: the converter takes the ratio and returns logical
   distances, and each widget that owns an `AnimatedValue` passes `MediaQuery`'s ratio.
3. The same converter argument, with the ratio carried by the presentation's `AnimationRegistry`.
4. A converter states each distance with its unit (`RestDistance`), and the motion kernel
   resolves device-pixel distances against the ratio of the `AnimationRegistry` it ticks on, at admission and
   again at the first tick after the ratio changes.
5. As 4, with a whole device pixel instead of half.

## Decision

Chosen option: 4, because the converter then says what it knows (which components are lengths)
and nothing it cannot know (the display), the ratio has one owner, and a ratio change re-plans a
run in flight without calling user code.

### §1 The rule for rest

This section states the whole rule. The clauses it changes from ADR-0155, ADR-0186 and ADR-0200
are marked **changed**; the rest is carried over unchanged so the superseded records need not be
read.

- A spring component rests within its rest distance of its target. Its speed limit is derived:
  the distance times the spring's natural angular frequency (`SpeedLimit::Derived`). A tolerance
  is `Tolerance::try_new(distance, SpeedLimit)`, where `SpeedLimit` is `Derived` or `AtMost(f64)`
  and `try_new` refuses a NaN, infinite or non-positive distance or `AtMost` speed.
- A friction run rests when its remaining glide `abs(velocity / ln(drag))` is within the distance,
  and a configured `AtMost` speed also bounds it.
- The rest time of a spring run is planned at admission from its distances and dynamics, so for a
  constant ratio it does not depend on which frame observes it. All spring components of one
  animated value share the latest native rest start, and their common Hermite interval is the
  shortest permitted duration at that start; the Hermite segment moves at most `31/27` of each
  distance and reaches the exact target with zero velocity. Curve motion ignores rest distances.
- **Changed:** a converter states each distance with its unit (§2), and a length rests within
  half a device pixel of the presentation the value moves on (§3), re-planned when that ratio
  changes (§4).
- **Changed:** the scroll physics take the ratio as a `DevicePixelRatio`, and the tolerance they
  build cannot fail (§5).

### §2 A rest distance names its unit

```rust
/// How close to its target a spring component must come to rest.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RestDistance {
    /// A length in logical pixels resting within this many device pixels of the target.
    DevicePixels(f64),
    /// A fixed distance in the component's own units (a fraction, an Oklab channel).
    Units(f64),
}

pub trait AnimationVector: /* sealed, as today */ {
    /// The same fixed width holding one `E` per component (`[E; N]` for `[f64; N]`).
    type Each<E: Copy + 'static>: AsRef<[E]> + Copy;
    // COMPONENTS and ZERO as today
}

pub trait MotionValue: Clone {
    type Vector: AnimationVector;
    fn to_vector(&self) -> Self::Vector;
    fn from_vector(v: Self::Vector) -> Self;
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance>;
}
```

`rest_thresholds` is removed, not deprecated: every manual converter fails to compile until it
states its units. The converter takes no ratio and is called once per admission, outside state
guards, as before.

| Value | Each component |
|---|---|
| `Offset`, `Size`, `Rect`, `EdgeInsets` | `DevicePixels(REST_DEVICE_PIXELS)` |
| `f64`, `Alignment`, `Color` (premultiplied Oklab) | `Units(0.001)` |

`REST_DEVICE_PIXELS` is `0.5`, the one constant of the rule (`flui_animation`), and
`DevicePixelRatio::to_logical` is the one conversion. A bare `f64` stays a fraction. A length the
framework animates moves as a length: `AnimatedContainer`'s width and height and
`AnimatedPositioned`'s six lengths animate a private converter of `flui-widgets` whose one
component is `DevicePixels(REST_DEVICE_PIXELS)`.

The derive concatenates its fields' distances in declaration order. A field whose written type is
`f64` needs one of two helper attributes, and a derive without it does not compile:

- `#[motion(length)]`: `DevicePixels(REST_DEVICE_PIXELS)`;
- `#[motion(fraction)]`: `Units(0.001)`.

Any other key, either key on a field whose written type is not `f64`, or both keys on one field,
is a compile error naming the field. Fields of other types take their own converter's distances.
The derive reads the written type, so a type alias of `f64`, or a type written as a macro that
expands to `f64`, is not seen as one and takes `f64`'s
`Units(0.001)`. A user's struct of an `Offset`, a `#[motion(length)]` width and a
`#[motion(fraction)]` opacity gets half a device pixel for the first three components and 0.001
for the fourth. A manual converter states each component's unit itself.

Admission validates every distance: a `Units(d)` must be finite and positive, a `DevicePixels(n)`
finite, positive, finite again once resolved at the smallest ratio the type admits (`n * 32`) and
positive once resolved at the largest (`n / 32`), so no ratio change can resolve it to infinity or
to zero. A refusal is
`AnimationError::ComponentSimulation { component, source }` (ADR-0198), and nothing of the run is
replaced.

### §3 The ratio comes from the presentation

- The ratio is stored once per presentation, in one `Rc<Cell<DevicePixelRatio>>` that the
  `PipelineOwner`, its `PipelineCell` and the presentation's `AnimationRegistryDriver` share. The owner and
  the cell share it as they share the leader watches, so `PipelineCell::device_pixel_ratio()` and
  the same read on a `WeakPipelineCell` borrow nothing a frame holds, and
  `PipelineOwner::device_pixel_ratio` reads the same value. An owner replaced through
  `PipelineCell::with_mut` takes the cell's store at its current value. Assembly hands the store
  to the driver (`PipelineCell::shared_device_pixel_ratio`, doc-hidden, into
  `AnimationRegistryDriver::share_device_pixel_ratio`) once both exist, so the registry reads every later
  write.
- The owner writes it: `PipelineOwner::set_device_pixel_ratio` stores the ratio and republishes
  semantics at it, and every writer of the owner's ratio reaches the registry. The runtime calls it
  through `PresentationState::set_device_pixel_ratio`: at assembly, with the window's ratio or
  `DevicePixelRatio::ONE` when the window reports none, and from the metrics dispatch through
  `UiRuntime::set_presentation_device_pixel_ratio`, which replaces
  `set_pipeline_device_pixel_ratio_for`, in the step that resizes the surface and after the
  resize, so a panicking resize leaves the old ratio. `AnimationRegistryDriver::set_device_pixel_ratio`
  writes whatever store the driver holds, its own until assembly shares the pipeline's; only a
  registry with no pipeline (a test of `flui-animation`) calls it.
- `MediaQueryData::device_pixel_ratio` is the media query's published copy, a value handed to
  widgets: assembly starts it at the ratio it writes to the owner, and the metrics dispatch
  refreshes it beside the owner's. The physics do not read it.
- `AnimationRegistry::device_pixel_ratio() -> DevicePixelRatio` (public) answers, in this order:
  - `DevicePixelRatio::ONE` when the registry, or the attached ancestor it would read from, is
    closed, whatever its driver set, since nothing ticks on it;
  - else the ratio of its own driver's store (every driver has one from its start);
  - else its parent's, while it is attached to that parent, whether or not either is muted (a mute
    stops ticks, not the display);
  - else `DevicePixelRatio::ONE` (a registry never attached, or detached).
- A driver's root attached under another registry (ADR-0382 §3) answers its own presentation's
  ratio.
- An `AnimatedValue` reads its `AnimationRegistry`'s ratio at admission. One built on no `AnimationRegistry` settles at
  once and holds no run, so it reads none.

### §4 A ratio change re-plans a spring run

At each tick a spring run compares its `AnimationRegistry`'s ratio with the one it was planned for. When they
differ and the tick is before the run's rest start, the run re-plans its rest from the
`RestDistance`s it holds: it resolves them, searches each component's rest time once and
synchronises the shared start, with the new start no earlier than the current tick, so the motion
before it is the analytic spring the run already follows and the C¹ joins hold. No converter is
called and nothing is allocated: admission reserves room for the rests a re-plan builds. If the
re-plan fails (an arithmetic overflow the admission bounds of §2 do not rule out), the run keeps
the plan it has, which still ends at the exact target. A run at or past its rest start, inside its
Hermite segment, keeps that segment.

**Changed:** for a run that sees a ratio change, the rest time depends on the tick that first
observes the new ratio. That is the only case where rest depends on frame partitions.

### §5 One rule for scroll physics

- `Tolerance::for_device_pixel_ratio(ratio: DevicePixelRatio) -> Self` gives the distance
  `ratio.to_logical(REST_DEVICE_PIXELS)` with `SpeedLimit::Derived`. It cannot fail, so ADR-0155
  §3's "produces no ballistic simulation" for a refused ratio, `SimulationParameter::DevicePixelRatio`
  and the `Option` of `ScrollMetrics::ballistic_tolerance` go.
- The ratio fields of `ScrollMetrics`, `ScrollStep` and `FlingStep` become `DevicePixelRatio`, and
  `rest_slop` becomes `ratio.to_logical(REST_DEVICE_PIXELS)`.
- Every scroll reader (`Scrollable`, the anchored drag, the collapsing header, the nested chain
  and `PlaneSource::sample`) reads the ratio from the pipeline cell it already holds (§3), so the
  1.0 read while a frame holds the pipeline goes. A reader whose presentation is gone reads
  `DevicePixelRatio::ONE`. `ScrollNotification`'s metrics carry the presentation's ratio.
- A fling acquires its ratio when it is released (ADR-0155 §2, carried over) and keeps that
  tolerance for its run: it is a controller simulation, not an `AnimatedValue`, and a
  window moved mid-fling reaches the next fling.
- A fling has no Hermite transition and snaps to its end at rest, so it jumps by at most half a
  device pixel there.

### Out of scope

The controller's `FLING_TOLERANCE` (`crates/flui-animation/src/controller.rs`) is 0.01 of the
controller's value, whatever that value measures: 0.01 px for a controller with pixel bounds, about
3 px for `fling_across` over a 304 px drawer. The controller has no converter to state a unit, so
its rest needs its own decision, and `docs/gaps.md` keeps it.

### Consequences

- Good, because a spring at a ratio of 3 rests 17 times coarser than before and stops about 2.8
  time constants sooner. Fewer frames are drawn, the scheduler idles sooner, and the motion looks
  the same because the difference is below a pixel.
- Good, because a fling and a spring follow one rule, written once (`REST_DEVICE_PIXELS` and
  `DevicePixelRatio::to_logical`), and a spring follows a window moved to another monitor at the
  next tick.
- Good, because neither a manual converter nor a derived struct with an `f64` field compiles
  without stating which components are lengths.
- Good, because every scroll reader sees the presentation's ratio, including during a frame.
- Bad, because every manual `MotionValue` and every derived one with an `f64` field breaks
  (allowed before 1.0).
- Bad, because a type alias of `f64`, or a type macro expanding to it, in a derived struct escapes
  the derive's check.
- Bad, because a fling released before a ratio change keeps its old tolerance to the end.

### Confirmation

- The compiler: `rest_distances` is the only method, its return type has one `RestDistance` per
  component, and `DevicePixelRatio` cannot be built outside `1/32..=32`
  (`crates/flui-painting/tests/compile_fail/device_pixel_ratio_literal.rs`).
- The trybuild cases `crates/flui-sdk/tests/ui/motion_field_unit.rs`: an unmarked `f64` field, an
  unknown key, `length` on a `Color` field and both keys on one field each fail with the field's
  name; `flui-macros`' unit test `a_field_written_f64_states_one_unit` adds a key with a value
  (`length = 2.0`), an empty list and a doubled attribute, each naming the field.
- Tests of `flui-animation`:
  - `library_converters_state_their_rest_units`: each of `Offset`, `Size`, `Rect`, `EdgeInsets`
    returns `DevicePixels(0.5)` for every component, and each of `f64`, `Alignment`, `Color`
    returns `Units(0.001)`;
  - `a_derived_value_takes_each_fields_rest_units`: a struct of an `Offset`, a `length` `f64` and
    a `fraction` `f64` returns `[DevicePixels(0.5); 3]` then `Units(0.001)`;
  - `an_offset_spring_rests_within_half_a_device_pixel`: at ratios 1 and 3 an `Offset` spring
    enters its rest transition within `0.5 / ratio` and not before; it rests sooner at 1 than at
    3, and both sooner than at 0.01 logical pixels;
  - `a_spring_reads_the_ratio_of_its_registry_at_admission`: at a ratio of 3 a move within half a
    logical pixel but beyond `0.5 / 3` does not rest at once, and a change between admission and
    the first tick re-plans a run that has not reached its rest start;
  - `a_ratio_change_re_plans_a_running_spring`: rising (1 to 3) and falling (3 to 1) mid-run,
    each rests within `0.5 / new ratio` with no jump in value or velocity at the re-plan; a change
    inside the Hermite segment keeps it; a mixed-unit struct keeps one shared rest start, and a
    value whose fraction comes before its length re-plans each component against its own
    distance;
  - `a_device_pixel_distance_that_does_not_resolve_at_every_ratio_is_refused`: a distance that
    overflows at the smallest ratio or resolves to zero at the largest;
  - `a_registry_reads_the_ratio_of_its_presentation`: attached, muted, detached and closed
    registries, and a driver root under another registry, answer as §3 lists;
  - `a_driver_reads_the_ratio_from_the_cell_it_shares`: a driver that shares a store answers its
    value, a write to the store reaches an attached registry, and the driver writes that store;
  - `tick_allocation`'s `a_steady_state_frame_allocates_nothing`: a seven-component spring
    re-plans on the frame path with no allocation.
- A test of `flui-rendering`, `a_replaced_owner_keeps_the_cells_ratio`: an owner replaced through
  `with_mut` on a cell at ratio 3 reads 3, its semantics publish at 3, and a later write reaches
  the cell and the store.
- Tests of `flui-runtime`: `the_pipeline_and_the_registry_share_the_presentation_ratio`, where the
  pipeline, the registry and the media query agree with no reported ratio, after assembly at
  ratio 2 through `PresentationFactory::assemble`, after a metrics change to 3, and after a
  metrics change whose surface resize panics; and
  `a_presentation_reads_the_ratio_of_the_pipeline_it_is_given`, where a presentation assembled
  around a pipeline at 3 reads 3 from its registry and its media query, and a later write to the
  owner reaches the registry.
- Tests of `flui-widgets`:
  - `an_animated_width_rests_within_half_a_device_pixel_of_its_presentation`: an
    `AnimatedContainer` width animation on a presentation at ratio 3 rests within `0.5 / 3`, at a
    time the rests at ratios 1 and 2 fall outside, with no widget passing the ratio;
  - `scroll_fling_rest_scales_with_device_pixel_ratio` asserts the rest distance through
    `Tolerance::for_device_pixel_ratio(DevicePixelRatio)`, and
    `a_fling_released_while_a_frame_holds_the_pipeline_rests_within_half_a_device_pixel` reads the
    ratio while a frame holds the pipeline;
  - `a_notification_carries_the_presentation_s_device_pixel_ratio`: a `ScrollNotification` on a
    ratio-3 presentation carries 3.
- ADR-0155, ADR-0186 and ADR-0200 carry `Superseded-by: ADR-0415`, and the documents that stated
  their rules (`crates/flui-animation/docs/ARCHITECTURE.md`, `crates/flui-animation/docs/GUIDE.md`,
  the docs and doctests of `MotionValue` and `Tolerance`, `crates/flui-macros/README.md`,
  `crates/flui-macros/ARCHITECTURE.md`, `crates/flui-runtime/ARCHITECTURE.md`) state this one.

## Pros and cons of the options

### 1. Keep the distances and record why

- Good, because nothing changes.
- Bad, because nothing on the display tells the rules apart, so the record would justify frames
  that change no pixel.
- Bad, because an `f64` length keeps resting at 0.001.

### 2. The converter takes the ratio; widgets pass `MediaQuery`'s

- Good, because the converter returns logical distances ready to use.
- Bad, because following a ratio change means calling the converter again, or the run keeps a
  stale distance.
- Bad, because every owner has to read and forward the ratio, and `AnimatedSize`'s render object
  has no `MediaQuery`. One forgotten owner is the old rule again.
- Bad, because `MediaQuery`'s ratio is an `f64` an application can override for a subtree, while
  what a user sees is the presentation's.
- Bad, because an `f64` length still cannot say it is a length.

### 3. The converter takes the ratio; the `AnimationRegistry` carries it

- Good, because one owner holds the ratio and no widget forwards it.
- Bad, because following a ratio change mid-run calls the converter, user code, from the tick;
  otherwise the run keeps a stale distance.
- Bad, because an `f64` length still cannot say it is a length.

### 4. Distances name their units; the kernel resolves them (chosen)

- Good, because the converter states a fact about its type and the kernel applies the display,
  so a ratio change re-plans the rest without user code.
- Good, because a length in an `f64` is named at the field, and an unnamed one does not compile.
- Bad, because `AnimationVector` gains a generic associated type to hold one `RestDistance` per
  component, and the kernel gains a re-plan path for a ratio change.

### 5. A whole device pixel

Flutter rests a fling within one device pixel (`distance: 1.0 / metrics.devicePixelRatio`,
`scroll_physics.dart:462-468`), and Compose rests a pixel value within one pixel
(`PxVisibilityThreshold = 1.0f`, `VisibilityThresholds.kt:39`; its comment at lines 34-38 asks for
thresholds adjusted for density, while `DpVisibilityThreshold` stays a fixed 0.4 dp).

- Good, because motion rests sooner still.
- Bad, because a fling snaps to its end at rest: a jump of a whole device pixel moves a visible
  edge by a pixel on the last frame, where half a pixel changes at most the rounding of one.
- Bad, because the spring's Hermite segment moves up to `31/27` of the distance, more than a
  device pixel of motion over the last frames.

## More information

Flutter's `Tolerance.defaultTolerance` is a fixed `1e-3` in whatever units a simulation moves
(`tolerance.dart:15-23`). ADR-0186 removed that by giving each component its own distance; this
record types which of them are lengths and resolves those against the display.

Revisit when a host reports a ratio per output region, so that one presentation spans two ratios.
