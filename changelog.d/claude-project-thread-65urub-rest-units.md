### Added

- **`flui-animation`**: `RestDistance` states the unit of a spring component's rest distance:
  `DevicePixels(n)` for a length in logical pixels, resolved against the device pixel ratio of
  the `Vsync` the value ticks on, or `Units(d)` in the component's own units.
  `REST_DEVICE_PIXELS` is `0.5`, and `AnimationVector::Each<E>` holds one `E` per component
  ([ADR-0415](/docs/adr/ADR-0415-motion-rests-within-half-a-device-pixel.md)).
- **`flui-animation`**: `Vsync::device_pixel_ratio` answers `DevicePixelRatio::ONE` for a closed
  registry, else the ratio its own `VsyncDriver` set with `VsyncDriver::set_device_pixel_ratio`,
  else its parent's while attached, else `DevicePixelRatio::ONE`.

### Changed

- **`flui-animation`**: `MotionValue::rest_distances` returns one `RestDistance` per component,
  so a manual converter states each component's unit. `Offset`, `Size`, `Rect` and
  `EdgeInsets` rest within half a device pixel instead of 0.01 logical pixels; `f64`,
  `Alignment` and `Color` keep `0.001`. Admission refuses a `DevicePixels` distance that
  overflows at `DevicePixelRatio::MIN` with `AnimationError::ComponentSimulation`.
- **`flui-animation`**: a spring run re-plans its rest at the first tick that reads a new device
  pixel ratio from its `Vsync`, before its Hermite transition, with no jump in value or velocity.
- **`flui-macros`**: `#[derive(MotionValue)]` requires `#[motion(length)]` or
  `#[motion(fraction)]` on every field whose written type is `f64`, and refuses a missing,
  unknown or doubled key, or a key on a field of another type, naming the field.
- **`flui-widgets`**: `AnimatedContainer`'s width and height and `AnimatedPositioned`'s six
  lengths rest within half a device pixel of their `Vsync`'s ratio instead of 0.001 logical
  pixels. No presentation sets that ratio yet, so it is 1 on every display.
