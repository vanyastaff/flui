### Fixed

- **flui-engine**: a stroke whose `Paint::stroke_miter_limit` is below 1, negative included,
  bevels every join instead of panicking inside the tessellator.
