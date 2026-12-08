### Added

- `flui_assets::ImageSource::memory(EncodedImage)` and `ImageSource::file(path)`: the image cache
  loads images held as bytes or named by a local path, and equal bytes in two allocations share
  one decode.
- `flui_platform::file::read_bounded` and `FileReadError`: the bounded, non-blocking reader of a
  local file that `DirectoryAssets` and the image cache share.

### Changed

- `ImageLoadErrorKind`'s `NotFound`, `NotAFile` and `Io` messages name the source, not only an
  asset.
