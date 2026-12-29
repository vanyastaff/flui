### Fixed

- **`flui-engine`**: an HDR highlight or a colour outside sRGB keeps its value when an
  `ImageFilter::Transform` with cubic sampling, or a fragment program's image at
  `FilterQuality::High`, magnifies it. Both cut it to `0..=1`, where an image draw did not.
