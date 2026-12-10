### Added

- **`flui-assets`**: `LoadPriority` and `SharedPriority`, given to a load through
  `LoadServices::priority`: loads shown in the viewport take the cache's load and decode slots
  before prefetched ones, and a priority set while its loads wait moves them
  ([ADR-0431](/docs/adr/ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md)).
- **`flui-painting`**: `Image::decode` and `Image::decode_at` decode a `KTX 2.0` container, so
  `Image::asset`, `Image::file` and `Image::memory` show a `.ktx2` image with its blocks uploaded
  as they are where the adapter has the format.
- **`flui-painting`**, **`flui`**: the `ktx2-software-decode` feature decodes `BC7`, `ETC2` and
  `ASTC 4x4` levels on the CPU, so every `Ktx2Format` shows on an adapter without the matching
  block compression; off by default.
- **`flui-objects`**: `DisplayDemand::painted`, whether a `RenderImage` has been painted.

### Changed

- **`flui-widgets`**: an `Image` laid out in a list's cache extent loads behind the images shown,
  and moves ahead once it is painted.

### Fixed

- **`flui-engine`**: a `BC1` RGB `KTX 2.0` image uploads its blocks as they are on an adapter with
  `BC` compression when no block selects the texel `BC1` RGBA would draw transparent, instead of
  always decoding on the CPU.
