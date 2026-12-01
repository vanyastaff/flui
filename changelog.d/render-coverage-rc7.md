### Added

- **`flui-widgets`**: `Image::color`, `Image::color_blend_mode` and `Image::opacity`. The colour
  is blended into each pixel, source-in by default, which keeps the image's transparent pixels
  transparent; the opacity then fades the result. Changing either repaints the image and
  leaves its layout alone.
- **`flui-objects`**: `RenderImage::set_color`, `RenderImage::set_color_blend_mode` and
  `RenderImage::set_opacity`, each marking paint.
