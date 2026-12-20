### Added
- `DecorationImage::filter_quality` and `DecorationImage::with_filter_quality`, `RenderImage::filter_quality` and `RenderImage::set_filter_quality`, and `flui_widgets::Image::filter_quality` (`FilterQuality::Low` by default) to select nearest, bilinear, trilinear mipmap, or Mitchell bicubic sampling on decorations, image render objects, and image widgets.

### Fixed
- `Canvas::draw_image_region`, `Canvas::draw_atlas`, and `Canvas::draw_image_nine_slice` now clamp nearest, bilinear, Mitchell bicubic, and minified mipmap taps strictly to the draw's source sub-rectangle so adjacent sprite-sheet and crop texels no longer bleed across boundaries.
- Minified straight-alpha images and `Shader::Image` fills at `FilterQuality::Medium` and `FilterQuality::High` now premultiply each loaded mip tap before bilinear, trilinear, and anisotropic averaging, eliminating dark grey fringes along opaque-to-transparent cutout edges, and Ultra HDR gain maps now generate and sample GPU mip chains when minified.
