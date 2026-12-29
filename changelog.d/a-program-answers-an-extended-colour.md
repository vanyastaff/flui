### Changed

- **`flui-engine`**, **`flui-painting`**: a `FragmentProgram` may answer a colour past `0.0..=1.0`, as a
  `Color` may: an HDR highlight, or a colour outside sRGB. Its host cut both to `0.0..=1.0`, so a program
  filter also cut what lay under it. The alpha is still held in `0.0..=1.0`. A translucent answer past one
  is brighter than it was on an 8-bit target too, where the product with its alpha is what is clipped.
- **`flui-painting`**: a `FragmentProgram` may not declare `answeredColor`, which its host uses.
