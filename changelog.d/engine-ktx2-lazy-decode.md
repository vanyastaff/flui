### Added

- **`flui-painting`**: `Image::content` answers what an image holds, `ImageContent::Pixels` or
  `ImageContent::Ktx2`, and `ImageContent::pixel_bytes` its pixel bytes where it has them, in the
  format `Image::pixels` names (`Rgba8` or `Rgba16Float`).
  `Ktx2DecodeError` says why a level does not decode: no CPU decoder in this build, blocks that do
  not decode, or no such level
  ([ADR-0474](/docs/adr/ADR-0474-an-image-holds-pixels-or-ktx2-blocks-and-a-ktx2-image-decodes-only-for-an-upload-that-needs-it.md)).
- **`flui-foundation`**: `RasterCounters::ktx2_levels_decoded` and `ktx2_images_refused` count the
  `KTX 2.0` levels a frame's uploads decoded on the CPU and the images they refused; the frame
  telemetry event and devtools' timeline carry both.
- **`flui-foundation`**: `testing::heap::peak_live_bytes_during` answers the most bytes a thread
  held at once while a closure ran, above what it held when the closure began (re-exported by
  `flui_testing::heap`).

### Changed

- **`flui-painting`**: an image built from a `KTX 2.0` container holds its blocks and no pixels:
  `Image::from_ktx2` no longer decodes its first level, so a 4096² `BC7` texture no longer keeps
  64 MiB of RGBA8 beside its blocks. `Ktx2Image::decode_level_rgba8` returns
  `Result<Vec<u8>, Ktx2DecodeError>` instead of `Option`. `Image` serializes a `KTX 2.0` image as
  its container under `ktx2`.
- **`flui-engine`**: a `KTX 2.0` image decodes only for an upload to a device without its format,
  one level at a time. An image whose levels do not decode is refused once, for every window of
  the context, and draws nothing, where it drew as a transparent image before; an external
  texture refuses a `KTX 2.0` frame with `ExternalTextureError::Ktx2Frame`.
- **`flui-painting`**: `EnvironmentMap::try_from_equirect` decodes a `KTX 2.0` image's first level
  itself and answers `EnvironmentMapError::Undecodable` for blocks this build cannot decode.
- **`flui-assets`**: the image cache charges a `KTX 2.0` entry the blocks of its levels.

### Removed

- **`flui-painting`**: `Image::data` and `Image::ktx2`; read `Image::content`.
