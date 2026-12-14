### Changed

- Fullscreen filter shaders (`blur`, `color_matrix`, `gamma`, `lut_1d`, `lut_3d`, `mode`, `morphology`, `resample`) and their encoders (`encode_single_source_filter` and `apply_lut`) now synthesize a 3-vertex oversized CCW triangle from `@builtin(vertex_index)` instead of 6-vertex quad lookup arrays, dropping unused UV interpolants in `lut_1d` and `lut_3d` (`flui-engine`).
