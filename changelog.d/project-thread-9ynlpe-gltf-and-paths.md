### Fixed

- **`flui-painting`**: a `.glb` is loaded as glTF 2.0 states it. A material that leaves out
  `metallicFactor` or `roughnessFactor`, and a primitive with no material, take 1 for both, where they
  came out as half-glossy plastic with their metallic map ignored; `baseColorFactor` is linear, so
  colours are no longer too dark, and `encode_single_mesh_glb` writes it linear; and tangents made for a
  primitive without them know a mirrored mapping, whose normal map was lit upside down.
- **`flui-painting`**: `PathMeasure::position_and_tangent_at` points along the chord at an end of a
  quadratic curve its control point stands on, such as SVG's `M0 0T0 100`. It answered `(1, 0)`.
- **`flui-painting`**: `Color::from_hex` refuses a sign among the digits (`#+12345`) and a second `#`.
