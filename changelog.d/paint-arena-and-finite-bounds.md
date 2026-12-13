### Fixed

- `DrawOp::Atlas` local bounds in `DisplayList::bounds` now transform each sprite's local `(0, 0, width, height)` box rather than its source UV coordinates in the atlas image, and projective per-sprite transforms report `DamageExtent::Unbounded`.
- Refused `Canvas::save_layer` commands whose `Paint` holds a non-finite stroke width, dash pattern, or shader now sanitize the replacement `DrawOp::SaveLayer` paint while preserving its finite colour and blend mode.
- `Canvas::intern_paint` and `DisplayList` recording now check the most recently interned paint slot in `O(1)` and bucket distinct paints with an `FxHashMap` index past eight entries (released on `take_recording` and `reset`), eliminating quadratic pool scans on paint-heavy canvases.
