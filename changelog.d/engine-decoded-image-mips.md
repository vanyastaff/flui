### Changed

- **`flui-engine`**, **`flui-painting`**: a decoded image drawn with `FilterQuality::Medium` or
  `FilterQuality::High` uploads with a GPU-generated mipmap chain (`resources/mipmap.rs`) and
  samples it with trilinear filtering, preventing aliasing on minification; `FilterQuality::Low`
  and `FilterQuality::None` keep a single texture level.
