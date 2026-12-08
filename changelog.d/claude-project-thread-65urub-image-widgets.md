### Changed

- `Image::memory` and `Image::file` (`MemoryImage`, `FileImage`) load through their UI runtime's
  image cache: every image of equal bytes, or of one path, in a runtime shares one decode and its
  pixels, which the runtime gives back under memory pressure. Without a cache they answer
  `ImageProviderError::ImageCacheUnavailable`.
- `flui-widgets`' `asset-images` feature is folded into `images`, which now pulls in
  `flui-assets`; `MemoryImage`, `FileImage`, `Image::memory` and `Image::file` need it.
- `MemoryImage::new` and `Image::memory` take `impl Into<Arc<[u8]>>`; `FileImage::new` and
  `Image::file` take `impl AsRef<Path>`.
- `FileImage::resolve` answers `RequiresAsyncResolve`: a file is read on the IO lane, through
  the same bounded, non-blocking reader as an asset.
- A missing file answers `ImageProviderError::SourceNotFound`, and a refused or failed read
  `AssetLoadFailed`.

### Removed

- `ImageProviderError::FileNotFound`, `ReadFailed` and `DecoderUnavailable`.
