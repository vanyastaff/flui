### Added

- **`flui-painting`**: `FragmentShader` gains up to four `ImageShader` slots (`ImageSlot`, `MAX_FRAGMENT_IMAGE_SLOTS`, `FragmentShader::try_image`, `images`, `image`, `is_finite`) covered by `PartialEq`, `serde`, display-list fingerprinting, finiteness validation, and paint-pool hashing ([ADR-0467](/docs/adr/ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)).
- **`flui-painting`**: `ImageFilter::Program { shader, reach }` and `ImageFilter::try_program` with closed `Reach` (`0.0..=256.0`, validated on construction and `Deserialize`, mapped to device pixels via `Reach::mapped_device_reach`).
- **`flui-engine`**, **`flui-app`**, **`flui`**: WGSL `flui_image(slot, uv)` with the tile modes and filter qualities of an image shader, read at level zero, `flui_input(offset)` clamped per axis to mapped reach with transparent out-of-content reads over dirty pooled targets, `ShaderMask` support for `Shader::Fragment` over mask bounds, `ProgramUse` (`Paint`, `Filter`, `Mask`) on `ProgramDraws` and `ProgramPipelineKey`, and fail-closed replay for missing slot images or pipeline failures.
- **`flui-foundation`**: `RasterCounters::shader_images_missing` counting image-shader and fragment-program draws refused when the texture cache cannot load a referenced image.

### Changed

- **`flui-painting`**: replaced `FragmentShader::with_f32` and `with_vec4` with fallible `try_f32` and `try_vec4` returning `FragmentShaderError` for non-finite values or out-of-range/misaligned offsets.
- **`flui-layer`**: `damage/closure.rs` matches every `ImageFilter` variant exhaustively with no wildcard arms and grows `ImageFilter::Program` damage per axis by its mapped device reach.
