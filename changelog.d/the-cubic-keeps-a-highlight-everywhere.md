### Fixed

- **`flui-engine`**: an HDR highlight or a colour outside sRGB keeps its value when an
  `ImageFilter::Transform` with cubic sampling magnifies it or a fragment program reads it from an image at
  `FilterQuality::High`. Both cut it to `0..=1`, where an image draw did not.

### Changed

- **`flui-painting`**: a `FragmentProgram` may not declare `ColorSpan`, `unit_span`, `span_with` or
  `clamp_to_span`, which its host uses; `clamp_premultiplied` is free to declare.
