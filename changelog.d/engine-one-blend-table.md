### Changed

- **`flui-engine`**: a `ColorFilter::Mode` with `BlendMode::Modulate` clamps its result to the
  unit range like the filter's other modes, so over a floating-point target whose destination is
  above 1.0 it no longer writes a value above 1.0.
