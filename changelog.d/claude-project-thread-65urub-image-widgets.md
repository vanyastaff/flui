### Changed

- `Image::memory` and `Image::file` (`MemoryImage`, `FileImage`) load through their UI runtime's
  image cache: every image of equal bytes, or of one path, in a runtime shares one decode and its
  pixels, which the runtime gives back under memory pressure. On a host without a cache each
  request decodes on its own and nothing is kept.
- `flui-widgets`' `asset-images` feature is folded into `images`, which now pulls in
  `flui-assets`; `MemoryImage`, `FileImage`, `Image::memory` and `Image::file` need it.
- `FileImage::new` and `Image::file` take `impl AsRef<Path>` in place of `impl Into<PathBuf>`.
- `FileImage::resolve` answers `RequiresAsyncResolve`: a file is read on the IO lane, through
  the same bounded, non-blocking reader as an asset.
- A missing file answers `ImageProviderError::SourceNotFound`, and a refused or failed read
  `AssetLoadFailed`.

### Removed

- `ImageProviderError::FileNotFound`, `ReadFailed` and `DecoderUnavailable`.
