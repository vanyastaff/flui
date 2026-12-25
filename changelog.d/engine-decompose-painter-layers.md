### Changed

- Decomposed `painter/layer.rs` (`1,558 -> 426` lines) into focused `painter::layer`, `painter::image_filter`, `painter::shader_mask`, `painter::opacity_elision`, and `painter::bounds` modules, unifying primitive device-pixel AABBs on exact Euclidean circle/arc half-extents (`hypot`) so rotated circles and arcs no longer inflate offscreen filter framebuffers by up to `sqrt(2)` per axis (`flui-engine`).

### Fixed

- `SrcOver` opacity-layer elision no longer expands `RectInstance::band` outer bounds outward by a second `stroke_width / 2`, allowing tight-bounded stroked-rectangle opacity layers to elide offscreen passes (`flui-engine`).
- A shader mask whose gradient blends in another colour space than sRGB, such as `GradientColorSpace::Oklab`, no longer fails with `Error::UnsupportedMaskShader` (`flui-engine`).
