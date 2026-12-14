### Fixed

- `DrawOp::Atlas` local bounds in `DisplayList::bounds` now transform each sprite's local `(0, 0, width, height)` box rather than its source UV coordinates in the atlas image, and projective per-sprite transforms report `DamageExtent::Unbounded`.
- Refused `Canvas::save_layer` commands whose `Paint` holds a non-finite stroke width, dash pattern, or shader now replace the `Paint` with a finite fill preserving its colour, blend mode, and anti-alias flag, while keeping an already-finite `Paint` unchanged.
- `Canvas::intern_paint` and `DisplayList` recording now check the most recently interned paint slot in `O(1)` and bucket distinct paints with a SipHash-seeded `HashMap` index once a recording interns more than eight distinct paints (released on `take_recording` and `reset`), eliminating quadratic pool scans on paint-heavy canvases.
