### Added

- `ImageRange` (`Sdr`, `Hdr`, `GainMapped`), `GainMap`, `GainMapPixels`, `GainMapChannels`, `GainMapMetadata` and `InvalidGainMap` in `flui-painting`, with `Image::range` and `Image::try_with_range`, which refuses a `KTX 2.0` image (`InvalidGainMap::NotPixels`); an image's serde form carries its range and refuses a gain map larger than its base or metadata out of range (ADR-0477). `Image::held_bytes` counts an image's pixels with its gain map's samples, or its `KTX 2.0` blocks, and the image cache charges it; a display list's fingerprint reads an image's range.- `Image::decode` decodes a PQ or HLG PNG, tagged by `cICP` or by a profile's `cicp` tag, scene-referred relative to 203-nit white as an `Rgba16Float` `ImageRange::Hdr` image, and keeps a JPEG's ISO 21496-1 or Ultra HDR gain map as `ImageRange::GainMapped`; a gain map that is malformed, out of range, larger than its base, past the decode budget or whose decode panics keeps the base and logs `image_gain_map_refused`.
- `flui-engine` samples every 2D image draw and image shader at its window's headroom: a gain map is weighted by it, and an HDR image on a window without headroom is scaled by its peak, keeping its hue, instead of clamped per channel.
- `flui_painting::testing::gain_mapped_jpeg` and `GainMapForm` build an ISO 21496-1 or Ultra HDR JPEG for tests.

### Changed

- A PNG decodes through `png` directly: a `cICP` chunk converts its colour, over an `iCCP` profile, and the `iCCP` profile is inflated with a 1 MiB bound. A reduced decode of a 16-bit PNG reduces at its own depth.
