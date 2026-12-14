### Changed

- **`flui-painting`**, **`flui-rendering`**, **`flui-layer`**: a query and a builder that returns
  `Self` are `#[must_use]` (`BorderSide::with_color` and `Color::with_alpha` among them), so a
  call whose result nothing reads is a compiler warning. `HostFontFeed::run` is run for its
  effect, and its result stays free to discard.
- **`flui-rendering`**: `testing::FrameReport` is `#[non_exhaustive]`; a pattern over it ends in
  `..`.
- **`flui-engine`**: `testing::ExternalTextureDescriptor` is `#[non_exhaustive]` and is built by
  `ExternalTextureDescriptor::new(sampling, alpha, color)`: a struct literal of it no longer
  compiles outside the crate.
