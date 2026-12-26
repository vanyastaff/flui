### Added

- **`flui-painting`**: `ImageFilter::device_sigma` and `ImageFilter::device_radius` answer the kernel a
  blur or a morphology is drawn with under a map, as a `DeviceKernel` with its two device lengths and
  whether the device axes hold the stated kernel
  ([ADR-0447](/docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).

### Changed

- **`flui-painting`**: a filter's numbers are types that hold no NaN and no infinity. A sigma and a radius
  are a `FilterLength`, the amount of a colour adjustment a `FilterAmount` and an opacity a `UnitAmount`:
  `ImageFilter::blur(FilterLength::new(4.0))`. `new` panics on a number that is not finite, at compile time
  in a const, and `try_new` returns `NonFiniteParameter`. `ColorMatrix` is built by `new` or `try_new`,
  read by `values()` and multiplied by `try_multiply`; `ColorFilter::matrix` takes one in place of twenty
  floats.
- **`flui-painting`**: `ColorFilter` is no longer `#[non_exhaustive]`, so a `match` over it needs no
  wildcard arm.
- **`flui-layer`**: `ImageFilterLayer` is built by `ImageFilterLayer::new(filter)` alone; `blur`, `blur_xy`,
  `blur_with_tile_mode`, `dilate`, `erode` and `matrix` are constructors of `ImageFilter`.

### Removed

- **`flui-painting`**: `ImageFilter::OverflowIndicator`, a debug-only variant that drew nothing.

### Fixed

- **`flui-engine`**: a backdrop filter whose blur or morphology is turned or sheared off the device axes,
  and a filter chain with one after such a transform step, is drawn, a morphology by the box around its
  kernel; its layer was left out of the frame. A length too large for the pass, or too small for an `f32`, no
  longer leaves the layer out either
  ([ADR-0447](/docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).
- **`flui-layer`**: the damage around a backdrop's morphology under a turn covers the box the renderer
  draws, up to √2 times the stated radius.
