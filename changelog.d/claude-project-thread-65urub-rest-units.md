### Added

- **`flui-animation`**: `RestDistance` states the unit of a spring component's rest distance:
  `DevicePixels(n)` for a length in logical pixels, resolved against the device pixel ratio of
  the `AnimationRegistry` the value ticks on, or `Units(d)` in the component's own units.
  `REST_DEVICE_PIXELS` is `0.5`, and `AnimationVector::Each<E>` holds one `E` per component
  ([ADR-0415](/docs/adr/ADR-0415-motion-rests-within-half-a-device-pixel.md)).
- **`flui-animation`**: `AnimationRegistry::device_pixel_ratio` answers `DevicePixelRatio::ONE` for a closed
  registry, else the value of its own `AnimationRegistryDriver`'s store, which the driver shares with its
  presentation's pipeline (`AnimationRegistryDriver::share_device_pixel_ratio`) or writes itself
  (`AnimationRegistryDriver::set_device_pixel_ratio`), else its parent's while attached, else
  `DevicePixelRatio::ONE`.
- **`flui-rendering`**: `PipelineCell::device_pixel_ratio` and
  `WeakPipelineCell::device_pixel_ratio` read the presentation's ratio without borrowing the
  owner, so a reader inside a frame sees it; the weak handle answers `DevicePixelRatio::ONE` once
  the presentation is gone.

### Changed

- **`flui-animation`**: `MotionValue::rest_distances` returns one `RestDistance` per component,
  so a manual converter states each component's unit. `Offset`, `Size`, `Rect` and
  `EdgeInsets` rest within half a device pixel instead of 0.01 logical pixels; `f64`,
  `Alignment` and `Color` keep `0.001`. Admission refuses a `DevicePixels` distance that
  overflows at `DevicePixelRatio::MIN` or resolves to zero at `DevicePixelRatio::MAX` with
  `AnimationError::ComponentSimulation`.
- **`flui-animation`**: a spring run re-plans its rest at the first tick that reads a new device
  pixel ratio from its `AnimationRegistry`, before its rest start, with no jump in value or velocity.
- **`flui-animation`**: `Tolerance::for_device_pixel_ratio` takes a `DevicePixelRatio` and
  returns a `Tolerance`, since every ratio in range gives a finite, positive distance.
- **`flui-macros`**: `#[derive(MotionValue)]` requires `#[motion(length)]` or
  `#[motion(fraction)]` on every field whose written type is `f64`, and refuses a missing,
  unknown, valued or doubled key, an empty list, or a key on a field of another type, naming the
  field.
- **`flui-runtime`**: each presentation stores its device pixel ratio once, in a store its pipeline
  owner, pipeline cell and animation registry share, written through the owner at assembly and at
  each metrics change, so springs on its lengths rest within half a device pixel of its display
  and any write of the owner's ratio reaches them.
- **`flui-widgets`**: `AnimatedContainer`'s width and height and `AnimatedPositioned`'s six
  lengths rest within half a device pixel of their presentation instead of 0.001 logical pixels.
- **`flui-widgets`**: `ScrollMetrics::device_pixel_ratio`, `ScrollStep::device_pixel_ratio` and
  `FlingStep::device_pixel_ratio` are `DevicePixelRatio`s, and `ScrollMetrics::with_device_pixel_ratio`
  takes one. The scroll physics read the presentation's ratio during a frame too, and a
  `ScrollNotification`'s metrics carry it instead of 1.0.

### Removed

- **`flui-animation`**: `SimulationParameter::DevicePixelRatio`, which no constructor refuses any
  more.
