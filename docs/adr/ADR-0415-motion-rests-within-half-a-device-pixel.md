# ADR-0415: Motion in logical pixels rests within half a device pixel of the presentation it animates on

- **Status:** Proposed (2026-12-07)
- **Date:** 2026-12-07
- **Supersedes:** [ADR-0155](ADR-0155-ballistic-rest-tolerance-from-device-pixel-ratio.md),
  [ADR-0186](ADR-0186-typed-animation-rest-thresholds.md) and
  [ADR-0200](ADR-0200-dynamics-derived-rest-velocity.md), each whole: this record states the
  whole rule for rest distances that the three and their partial supersessions split
- **Related:** [ADR-0198](ADR-0198-typed-animation-admission-errors.md) (the admission error a
  refused distance returns, unchanged), [ADR-0189](ADR-0189-coordinated-property-motion-admission.md)
  (coordinated admission), [ADR-0382](ADR-0382-a-presentation-drives-its-animation-registry-through-a-vsyncdriver.md)
  (the presentation's `VsyncDriver` owns its `Vsync`)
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
| A spring on an `f64` that is a length (`AnimatedContainer`'s width and height, `AnimatedPositioned`'s edges) | 0.001 "units" | 0.001 | ADR-0186 |

A spring that rests finer than any pixel keeps the presentation drawing frames that change no
pixel. Against half a device pixel, 0.01 is 17 times finer at a ratio of 3 and 50 times at 1, and
a critically damped spring needs about `ln(17) ≈ 2.8` more time constants to close that gap (about
13 frames at 60 Hz for a 500 ms spring). An `f64` length at 0.001 is 500 times finer at a ratio
of 1. ADR-0186 calls its distances "conservative type defaults, not a device-pixel visibility
guarantee", and its converter has no way to say a component is a length: `rest_thresholds()`
returns numbers in "the component's own units", and an `f64` cannot tell a width from an opacity.

The ratio also has readers that do not agree. The scroll physics read
`PipelineOwner::device_pixel_ratio` and fall back to 1.0 while a frame holds the pipeline
(`crates/flui-widgets/src/scroll/nested/plane.rs`), so a fling released during layout rests at
half a logical pixel on a ratio-3 display. Half a device pixel is written in more than one place:
`Tolerance::for_device_pixel_ratio` in `crates/flui-animation/src/simulation.rs` and `rest_slop`
in `crates/flui-widgets/src/scroll/scroll_physics.rs`.

Which one rule decides rest for motion in logical pixels, how does a converter say which of its
components are lengths, where does the ratio come from, and what happens when it changes while a
value moves?

## Decision drivers

- What a user can see is a device pixel. A rest the display cannot show costs frames, a wakeup
  and a scheduler that does not idle.
- One owner for the ratio: the presentation, which already owns the frame clock that animations
  tick on.
- Rules are types: a converter states the unit of each rest distance, so a length cannot be given
  a unitless distance by accident, and an out-of-range ratio cannot reach the arithmetic.
- Sampling and ratio changes run no converter code (ADR-0186's guard-free admission stays).
- A window moved to another monitor changes the ratio while values move, and a run in flight
  follows it.
- Every owner of an `AnimatedValue` (implicit animations, `AnimatedAlign`, `AnimatedSize`'s render
  object, scroll activities, the Material indicators) follows the ratio with no code of its own.

## Considered options

1. Keep the distances of ADR-0186 and record why they differ from the fling.
2. `rest_thresholds(ratio: DevicePixelRatio)`: the converter takes the ratio and returns logical
   distances, and each widget that owns an `AnimatedValue` passes `MediaQuery`'s ratio.
3. The same converter argument, with the ratio carried by the presentation's `Vsync`.
4. A converter states each distance with its unit (`RestDistance`), and the motion kernel
   resolves device-pixel distances against the ratio of the `Vsync` it ticks on, at admission and
   again whenever the ratio changes.
5. As 4, with a whole device pixel instead of half.

## Decision

Chosen option: 4, because the converter then says what it knows (which components are lengths)
and nothing it cannot know (the display), the ratio has one owner, and a ratio change rescales a
run in flight without calling user code.

### §1 A rest distance names its unit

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
states its units. The converter takes no ratio, so it is called once per admission, as ADR-0186
has it, and never when the ratio changes.

The library's converters:

| Value | Each component |
|---|---|
| `Offset`, `Size`, `Rect`, `EdgeInsets` | `DevicePixels(REST_DEVICE_PIXELS)` |
| `f64`, `Alignment`, `Color` (premultiplied Oklab) | `Units(0.001)` |

`REST_DEVICE_PIXELS` is `0.5`, the one constant of the rule (`flui_animation`), and
`DevicePixelRatio::to_logical` is the one conversion. An `f64` stays unitless, since most `f64`
motion is a fraction. A length owned by the framework moves as a length: `AnimatedContainer`'s
width and height and `AnimatedPositioned`'s edges animate a private converter of `flui-widgets`
whose one component is `DevicePixels(REST_DEVICE_PIXELS)`.

The derive concatenates its fields' distances in declaration order, as today. A field that is a
length in an `f64` is marked `#[motion(length)]`, which gives it `DevicePixels(REST_DEVICE_PIXELS)`;
an unmarked `f64` keeps `Units(0.001)`. A user's struct of an `Offset`, an `f64` width marked
`length` and an opacity gets half a device pixel for the first three components and 0.001 for the
fourth. A manual converter of the user's own type states each component's unit, and the trait's
documentation names `DevicePixels(REST_DEVICE_PIXELS)` for lengths.

Admission validates every distance as ADR-0186 did: a distance that is not finite and positive is
refused with `AnimationError::ComponentSimulation { component, source }` (ADR-0198), and nothing of
the run is replaced.

### §2 The kernel resolves distances against the ratio

A run holds the `RestDistance`s it was admitted with and the logical distances resolved from them:
`DevicePixels(n)` resolves to `ratio.to_logical(n)`, `Units(d)` to `d`. The spring's speed limit
is derived from each resolved distance and the spring's natural rate (`SpeedLimit::Derived`, as
ADR-0200 has it). The run's Hermite rest transition starts from the resolved distances and reaches
the exact target with zero velocity, with all components of one value sharing the latest native
rest start (as ADR-0186 has it).

At each tick the run compares the ratio of its `Vsync` with the one it resolved against. When they
differ it resolves again before testing rest: a multiplication per device-pixel component, no
converter call, no allocation. A run already inside its Hermite transition keeps that segment,
which ends at the exact target either way.

### §3 The ratio comes from the presentation through its `Vsync`

- `VsyncDriver::set_device_pixel_ratio(DevicePixelRatio)` stores the presentation's ratio in its
  root `Vsync`.
- `Vsync::device_pixel_ratio() -> DevicePixelRatio` (public) answers, in this order:
  - the ratio its own driver set;
  - else its parent's, while it is attached to that parent, whether or not either is muted
    (a mute stops ticks, not the display);
  - else `DevicePixelRatio::ONE` (a registry never attached, detached or closed).
- A driver's root attached under another registry (ADR-0382 §3) answers its own presentation's
  ratio.
- The runtime writes the ratio in one function, `UiRuntime::set_presentation_device_pixel_ratio`,
  which sets both the pipeline owner and the driver. Assembly calls it once both exist, and the
  metrics dispatch calls it in the step that resizes the surface, so a panicking resize leaves
  both at the old ratio.
- The scroll physics read the ratio from the presentation's `Vsync` (`VsyncScope`) instead of the
  pipeline. The 1.0 that ADR-0155 §3 reads while a frame holds the pipeline goes, because reading
  a `Vsync`'s ratio borrows nothing the frame holds.

An `AnimatedValue` built on no `Vsync` settles at once and holds no run, so it never reads a ratio.

### §4 One rule for scroll physics

- `Tolerance::for_device_pixel_ratio(ratio: DevicePixelRatio) -> Self` gives the distance
  `ratio.to_logical(REST_DEVICE_PIXELS)` with `SpeedLimit::Derived`. It cannot fail, since the
  type rules out the ratios it used to refuse, so ADR-0155 §3's "produces no ballistic simulation"
  for a refused ratio and `SimulationParameter::DevicePixelRatio` go.
- `ScrollMetrics::device_pixel_ratio` becomes a `DevicePixelRatio` (with
  `ScrollMetrics::device_pixel_ratio(ratio)` as its builder), and `rest_slop` becomes
  `ratio.to_logical(REST_DEVICE_PIXELS)`.
- A fling has no Hermite transition and snaps to its end at rest, so it jumps by at most half a
  device pixel there.

### Out of scope

The controller's `FLING_TOLERANCE` (`crates/flui-animation/src/controller.rs`) is 0.01 of the
controller's value, whatever that value measures. A controller with pixel bounds rests within
0.01 px, and `fling_across` over a 304 px drawer rests within about 3 px. The controller has no
converter to state a unit, so its rest needs its own decision, and `docs/gaps.md` keeps it.

### Consequences

- Good, because a spring at a ratio of 3 rests 17 times coarser than before and stops about 2.8
  time constants sooner. Fewer frames are drawn, the scheduler idles sooner, and the motion looks
  the same because the difference is below a pixel.
- Good, because a fling and a spring follow one rule, written once (`REST_DEVICE_PIXELS` and
  `DevicePixelRatio::to_logical`), and a window moved to another monitor reaches both within a
  tick.
- Good, because a converter cannot be written without stating which of its components are
  lengths, and a derived struct says it per field.
- Good, because the scroll physics no longer read a made-up 1.0 while a frame holds the pipeline.
- Bad, because every manual `MotionValue` breaks (allowed before 1.0), and a derived one needs
  `#[motion(length)]` on each `f64` length to gain the rule.
- Bad, because `Vsync` gains a second piece of presentation state besides the clock.
- Neutral, because curve motion ignores rest distances, as before.

### Confirmation

- The compiler: `rest_distances` is the only method, its return type has one `RestDistance` per
  component, and `DevicePixelRatio` cannot be built outside `1/32..=32`
  (`crates/flui-painting/tests/compile_fail/device_pixel_ratio_literal.rs`).
- Tests of `flui-animation`:
  - `library_converters_state_their_rest_units`: each of `Offset`, `Size`, `Rect`, `EdgeInsets`
    returns `DevicePixels(0.5)` for every component, and each of `f64`, `Alignment`, `Color`
    returns `Units(0.001)`;
  - `a_derived_value_takes_each_fields_rest_units`: a struct of an `Offset`, a `#[motion(length)]`
    `f64` and an `f64` returns `[DevicePixels(0.5); 3]` then `Units(0.001)`;
  - `an_offset_spring_rests_within_half_a_device_pixel`: at ratios 1 and 3 an `Offset` spring
    enters its rest transition within `0.5 / ratio` and not before; it rests sooner at 1 than at
    3, and both sooner than at 0.01 logical pixels;
  - `a_ratio_change_rescales_a_running_spring`: a spring admitted at ratio 1 whose `Vsync` moves
    to ratio 3 mid-run rests within `0.5 / 3`;
  - `a_vsync_reads_the_ratio_of_its_presentation`: attached, muted, detached and closed
    registries, and a driver root under another registry, answer as §3 lists.
- A test of `flui-runtime`, `the_pipeline_and_the_vsync_share_the_presentation_ratio`: after
  assembly at ratio 2, after a metrics change to 3, and after a metrics change whose surface
  resize panics.
- Tests of `flui-widgets`:
  - an `AnimatedContainer` width animation on a presentation at ratio 3 rests within `0.5 / 3`
    with no widget passing the ratio;
  - `scroll_fling_rest_scales_with_device_pixel_ratio` asserts the rest distance through
    `Tolerance::for_device_pixel_ratio(DevicePixelRatio)`, and a fling released while a frame
    holds the pipeline rests within `0.5 / ratio`.
- The change that builds §1 to §4 rewrites the documents that state the old rule
  (`crates/flui-animation/docs/ARCHITECTURE.md`, the docs and doctests of `MotionValue` and
  `Tolerance` in `crates/flui-animation/src/motion_value.rs` and `simulation.rs`, `docs/GUIDE.md`,
  the `docs/gaps.md` entry "Two rest distances for logical pixels"), and sets
  `Superseded-by: ADR-0415` on ADR-0155, ADR-0186 and ADR-0200.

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

### 3. The converter takes the ratio; the `Vsync` carries it

- Good, because one owner holds the ratio and no widget forwards it.
- Bad, because following a ratio change mid-run calls the converter, user code, from the tick;
  otherwise the run keeps a stale distance.
- Bad, because an `f64` length still cannot say it is a length.

### 4. Distances name their units; the kernel resolves them (chosen)

- Good, because the converter states a fact about its type and the kernel applies the display,
  so a ratio change costs a multiplication and calls no user code.
- Good, because a length in an `f64` gets the rule through a field attribute or a private
  converter.
- Bad, because `AnimationVector` gains a generic associated type to hold one `RestDistance` per
  component.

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
