### Added

- `flui_painting::paint::{BlurStyle, MaskFilter}` and `Paint::mask_filter` for Gaussian alpha-mask blurs (`Normal`, `Solid`, `Outer`, `Inner`) evaluated analytically on SDF shapes (`shadow.wgsl`, zero extra passes) and via the frame render-graph coverage-mask blur on arbitrary paths (ADR-0455).
- `Paint::stroke_miter_limit` (default `4.0`) threaded through `DisplayList` fingerprinting, finiteness checks, `PathCache`, and `lyon` stroke tessellation (ADR-0455).

### Fixed

- `PointMode::Points` now fills solid discs for `StrokeCap::Round` and solid transform-respecting centered squares for `StrokeCap::Butt` and `StrokeCap::Square` instead of stroking hollow circles (ADR-0455).
