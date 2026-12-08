### Added

- **`flui-painting`**: `Image::decode_at` decodes encoded bytes and keeps them at the size its
  callback answers for the source's size, reduced in premultiplied alpha (a block average past
  one half, a triangle filter above), and returns a `DecodedImage` with the source's size beside
  the pixels. `decode_step` rounds a drawn size up to the next step of `2^(-1/4)` of the source
  (ADR-0422).
