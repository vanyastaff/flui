### Added

- **`flui-painting`**: `Image::decode_at` decodes encoded bytes and keeps them at the size its
  callback answers for the source's size, reduced in premultiplied alpha through
  `fast_image_resize` (a box filter where both axes keep half or less, a triangle filter where
  either keeps more), and returns a `DecodedImage` with the source's size beside the pixels and
  `covers` to tell whether it holds a size. `decode_step` rounds a drawn size up to the next step
  of `2^(-1/4)` of the source (ADR-0422).
