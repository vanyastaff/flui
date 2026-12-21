### Fixed

- Non-idempotent tessellated strokes (translucent `SrcOver`, Porter-Duff modes, `ImageShader`, `FragmentShader`, subpixel-widened strokes, overlapping dash caps, and crossing `PointMode::Lines`) now blend each covered sample once using per-draw monotonic `Depth16Unorm` depth steps (`CompareFunction::Greater`) in their render pass, with atomic `(colour, depth)` admission and graceful hard-limit downgrade (ADR-0481).

### Added

- `ProgramDraws::stroked_mesh` to precompile and retain single-coverage `Depth16Unorm` pipelines for registered fragment programs drawn as stroked path meshes (ADR-0481).
