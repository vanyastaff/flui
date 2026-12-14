### Changed

- Stored 2D affine `TransformLayer` matrices inline in `[f64; 6]` (64 bytes, with general 3D matrices behind `Arc<Matrix4>`), shared `OpacityLayer`'s optional `MotionTrack` behind `Arc` (40 bytes), and moved payloads above 40 bytes on `flui_layer::Layer` (`ClipRRect`, `ClipPath`, `ClipSuperellipse`, `ColorFilter`, `ImageFilter`, `ShaderMask`, `BackdropFilter`, `Follower`, `AnnotatedRegion`, `MeshSurface`) behind `Arc`, reducing `size_of::<Layer>()` and `size_of::<Effect>()` from 160 bytes to one 64-byte cache line with zero heap allocation on steady animation ticks and `Effect::clone`.
- Changed `TransformLayer::transform` to return `Matrix4` by value, removed `const` from `TransformLayer::at_rest`, `TransformLayer::moving`, and `OpacityLayer::track`, removed `Copy` from `OpacityLayer`, and widened `OpacityLayer::tracked` to accept `impl Into<Arc<MotionTrack>>`.

### Fixed

- Folded composed `BackdropFilterLayer` read closures backwards across transform and kernel stages, accounted for per-axis CTM scaling on Dual Kawase backdrop blur reach, and treated non-finite blur sigmas, morphology radii, bounds and transforms as `Closure::Unbounded`.
- Committed layout, compositing-bits, initial-paint and parent membership dirty marks before invoking user `RenderObject::is_repaint_boundary`, `RenderObject::attach`, or visual-update callbacks across all `PipelineOwner` insertion paths, rolling back unreturned rootless nodes when insertion unwinds.
