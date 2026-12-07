# ADR-0415: Motion in logical pixels rests within half a device pixel of the presentation it animates on

- **Status:** Proposed (2026-12-07)
- **Date:** 2026-12-07
- **Related:** [ADR-0186](ADR-0186-typed-animation-rest-thresholds.md) (the converter owns its
  rest distances; this record replaces its fixed 0.01 logical pixels for geometry),
  [ADR-0155](ADR-0155-ballistic-rest-tolerance-from-device-pixel-ratio.md) (the fling's half a
  device pixel, which this record makes the one rule), [ADR-0200](ADR-0200-dynamics-derived-rest-velocity.md)
  (the speed criterion derived from the distance), [ADR-0382](ADR-0382-a-presentation-drives-its-animation-registry-through-a-vsyncdriver.md) (the
  presentation's `VsyncDriver` owns its `Vsync`)
- **Sources:** `flutter/flutter@3.50.1` `packages/flutter/lib/src/widgets/scroll_physics.dart:462-468`
  and `packages/flutter/lib/src/physics/tolerance.dart:15-23`;
  `androidx/androidx@androidx-main`
  `compose/animation/animation-core/src/commonMain/kotlin/androidx/compose/animation/core/VisibilityThresholds.kt:32-58`
  (read 2026-12-07)

## Context and problem statement

Two rules decide when motion in logical pixels is at rest:

| Motion | Rest distance | At a ratio of 3 | Where |
|---|---|---|---|
| A scroll fling, page snap, overscroll spring | half a device pixel, `0.5 / ratio` logical px | 0.167 | `Tolerance::for_device_pixel_ratio` (ADR-0155) |
| A spring on an `Offset`, `Size`, `Rect` or `EdgeInsets` | 0.01 logical px on every display | 0.01 | `MotionValue::rest_thresholds()` (`crates/flui-animation/src/motion_value.rs`, ADR-0186) |

A spring that rests 17 times finer than any pixel at a ratio of 3 (50 times at 1) runs on through
frames that change no pixel: a critically damped spring needs about `ln(17) ≈ 2.8` more time
constants to close the gap, each a frame the presentation draws, a wakeup on battery, and a
`Vsync` that keeps the scheduler awake. ADR-0186 says of the 0.01: "conservative type defaults,
not a device-pixel visibility guarantee". The ratio never reaches the converter:
`rest_thresholds()` takes no argument, and an `AnimatedValue` does not know which presentation it
moves on.

The controller's `FLING_TOLERANCE` (`crates/flui-animation/src/controller.rs`) is 0.01 of the
controller's unitless `0..=1` value, not of logical pixels, and is out of scope.

Which one rule decides rest for motion in logical pixels, where does the ratio come from, and what
happens when it changes while a value moves?

## Decision drivers

- What a user can see is a device pixel. A rest the display cannot show costs frames.
- One source per fact: the ratio belongs to the presentation (`PipelineOwner::device_pixel_ratio`,
  a `DevicePixelRatio`), as the frame clock does.
- Rules are types: a converter cannot forget the ratio, and an out-of-range ratio does not
  compile into a threshold.
- ADR-0186 stands: the converter owns the units of its components, thresholds are taken at
  admission outside state guards, and sampling runs no converter code.
- A window moved to another monitor changes the ratio while values move.
- No widget re-plumbs the ratio by hand: every owner of an `AnimatedValue` (implicit animations,
  `AnimatedAlign`, `AnimatedSize`'s render object, the Material indicators) has to follow it.

## Considered options

1. Keep 0.01 logical pixels and write down why the two rules differ.
2. The ratio is an argument of the converter, and each widget that owns an `AnimatedValue` reads
   `MediaQuery`'s ratio and passes it to the value.
3. The ratio is an argument of the converter, and the presentation's `Vsync` carries it to every
   value registered on it.
4. The ratio is read at every sample, so the rest distance follows it within a frame.

## Decision

Chosen option: 3, because the ratio then has one owner, the presentation, and reaches every value
that moves on it the way its frames do, with no widget code.

### §1 The converter takes the ratio

```rust
pub trait MotionValue: Clone {
    type Vector: AnimationVector;
    fn to_vector(&self) -> Self::Vector;
    fn from_vector(v: Self::Vector) -> Self;
    /// Positive finite rest distances in each component's own units, for a value shown at
    /// `ratio` device pixels per logical pixel.
    fn rest_thresholds(ratio: DevicePixelRatio) -> Self::Vector;
}
```

The argument is `flui_foundation::geometry::DevicePixelRatio`, the validated ratio the pipeline
already publishes (`1/32..=32`), not a new type. A component in logical pixels rests within half
a device pixel, `flui_animation::half_device_pixel(ratio)`, which is `0.5 / ratio.get()` and is
finite and positive for every ratio the type admits. `Offset`, `Size`, `Rect` and `EdgeInsets`
use it for each component. `f64`, `Alignment` and `Color` (premultiplied Oklab) keep 0.001 in
their own units and ignore the ratio. The `MotionValue` derive passes the ratio to each field
and concatenates the results, so a user's struct of an `Offset` and an opacity gets half a device
pixel for the first two components and 0.001 for the third. A manual converter of the user's own
type decides for its components: the trait's documentation names half a device pixel for logical
pixels.

### §2 The ratio comes from the presentation through its `Vsync`

`VsyncDriver::set_device_pixel_ratio(DevicePixelRatio)` is called by the runtime when the
presentation's metrics change, before the next tick. `Vsync::device_pixel_ratio()` returns the
ratio of the registry, and a child registry (`Vsync::attach_child`) returns its live parent's. An
`AnimatedValue` reads its vsync's ratio each time it admits a spring run (`animate_to`,
`retarget`, `set_motion`) and passes it to `rest_thresholds`. A value built without a vsync
(`build_on(None)`, a test that ticks by hand) uses `DevicePixelRatio::ONE`, unless its builder
names one with `device_pixel_ratio(ratio)`, which also overrides a vsync's.

### §3 A change of ratio applies from the next admission

A run keeps the thresholds it was admitted with. When the ratio changes mid-run, the run rests at
the old distance and the next admission takes the new one. Nothing visible depends on it: at rest
the motion enters the Hermite transition of ADR-0186, which reaches the exact target with zero
velocity, so a stale distance changes when the last frames come, not where the value lands. A
coarser old ratio ends the motion a few frames early, still without a jump; a finer one runs a
few frames longer. Re-admitting every running value on a change would call converters from the
driver's ratio update, which ADR-0186 keeps outside the frame path.

### §4 One function for both rules

`half_device_pixel(ratio: DevicePixelRatio) -> f64` is the one place the rule is written.
`Tolerance::for_device_pixel_ratio` takes a `DevicePixelRatio` and returns `Self`; it can no
longer fail, since the type rules out the ratios it used to refuse. The scroll physics pass the
presentation's `DevicePixelRatio` instead of an `f64`.

### Consequences

- Good, because a spring at a ratio of 3 rests 17 times coarser than before and stops about 2.8
  time constants sooner. Fewer frames are drawn and the scheduler idles sooner, and the motion
  looks the same because the difference is below a pixel.
- Good, because the fling and the spring follow one rule written once, and a window moved to
  another monitor reaches both.
- Good, because a converter cannot be written without deciding what the ratio means for its
  components (the compiler refuses the old signature).
- Bad, because it breaks every manual `MotionValue` implementation: each gains an argument. That
  is allowed before 1.0, and the derive needs no change from its users.
- Bad, because a run admitted before a ratio change keeps its old distance until it ends.
- Neutral, because curve motion still ignores the thresholds (ADR-0186).

### Confirmation

- The compiler: `rest_thresholds(DevicePixelRatio)` is the only signature, and `DevicePixelRatio`
  cannot be built outside its range (`crates/flui-painting/tests/compile_fail/device_pixel_ratio_literal.rs`).
- Tests of `flui-animation`:
  - an `Offset` spring at ratios 1 and 3 settles within `0.5 / ratio` and settles sooner at 1;
  - a derived struct of an `Offset` and an `f64` gets `[0.5 / ratio; 2]` and `0.001`;
  - a value on a child `Vsync` takes the parent's ratio, and one admitted after
    `set_device_pixel_ratio` takes the new ratio while a running one keeps its own.
- A test of `flui-widgets`: an implicit animation of a padding on a presentation at ratio 3 rests
  in fewer frames than at ratio 1, with no widget passing the ratio.
- The scroll physics' `scroll_fling_rest_scales_with_device_pixel_ratio` keeps passing through
  the typed `Tolerance::for_device_pixel_ratio`.
- `docs/gaps.md` "Two rest distances for logical pixels" is removed by the change that builds §1
  to §4.

## Pros and cons of the options

### 1. Keep 0.01 logical pixels and record why

- Good, because nothing changes.
- Bad, because nothing on the display tells the two rules apart, so there is no reason to record
  why they differ. What remains are frames that change no pixel, and the 50 times at a ratio of 1
  is the worst case.
- Bad, because Compose, the framework closest to FLUI's typed thresholds, rests a pixel value
  within one pixel (`PxVisibilityThreshold = 1.0f`). Its source notes that "different screens
  have varying densities, so thresholds should be adjusted accordingly", yet it keeps a fixed
  0.4 dp for `Dp`, the weakness this option would copy.

### 2. Each widget passes `MediaQuery`'s ratio

- Good, because no animation type changes beyond the converter.
- Bad, because every owner of an `AnimatedValue` has to read and forward the ratio, and
  `AnimatedSize`'s render object has no `MediaQuery`. One forgotten owner is the old rule again,
  and nothing finds it.
- Bad, because `MediaQuery`'s ratio is an `f64` an application can override for a subtree. The
  ratio that decides what a user sees is the presentation's.

### 3. The presentation's `Vsync` carries the ratio (chosen)

- Good, because one owner holds the ratio and every value that ticks on the presentation reads it,
  render objects included.
- Good, because the vsync is already how a value finds its presentation (ADR-0382), so no new
  handle is threaded.
- Bad, because `Vsync` gains a second piece of presentation state besides the clock, and a child
  registry has to follow its parent's ratio.

### 4. Read the ratio at every sample

- Good, because a ratio change takes effect within a frame.
- Bad, because a sample would call `rest_thresholds`, user code for a derived or manual converter,
  inside the tick. ADR-0186 keeps converter calls at admission, outside state guards.
- Bad, because §3 shows the delay is invisible, so the cost buys nothing a user sees.

## More information

Flutter has the same split: `ScrollPhysics.toleranceFor` rests a fling within one device pixel
(`distance: 1.0 / metrics.devicePixelRatio`, `scroll_physics.dart:462-468`), while a
`Simulation`'s `Tolerance.defaultTolerance` is a fixed `1e-3` (`tolerance.dart:15-23`) whatever its
units. FLUI keeps the fling's half a device pixel (ADR-0155), finer than Flutter's whole pixel,
because the Hermite transition removes the jump a coarser rest would cause.

Revisit when a host reports a ratio per output region, so that one presentation spans two
ratios.
