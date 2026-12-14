### Fixed

- Bounded `sweep_angle` to `[-TAU, TAU]`, scaled curve tolerances for gigantic finite radii, and guarded non-finite or overflowing geometry in `flui_painting::paint::Path::{add_arc, add_oval}` and `flui_engine` arc tessellation to prevent unbounded cubic Bezier allocation (OOM) and `f64` overflow.
- Normalized weights before coordinate scaling in `Path::conic_to` to avoid intermediate overflow to `Inf`/`NaN` for large finite weights.
- Clamped anti-aliasing gradient widths to `>= 1e-6` in `circle_instanced.wgsl`, `circle_compact_z.wgsl`, and `arc_instanced.wgsl` to avoid WGSL `smoothstep(0.0, 0.0, d)` undefined behavior at even-aligned pixel centers.

### Changed

- Threaded `SegmentPool` through `AdvancedShape`, `OpacityLayer`, and `Filter` replay paths to recycle draw-segment and path arenas across frames.
- Reused the remapped segment vertex buffer in place for `BlendMode::Plus` in `GpuReplay::render_ssaa_path` instead of cloning the segment a second time.
- Preserved prepared-permit vector capacity across frames via `GpuResources::drain_prepared_permits_into`.
