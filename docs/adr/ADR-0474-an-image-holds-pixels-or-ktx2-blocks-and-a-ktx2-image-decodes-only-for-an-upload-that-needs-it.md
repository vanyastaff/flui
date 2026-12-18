# ADR-0474: An image holds pixels or KTX2 blocks, and a KTX2 image decodes only for an upload that needs it

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-17
- **Supersedes:** [ADR-0431](ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md)
  §3 in part: the first level an image built from a container kept as RGBA8. Its load path, its
  source size and its `BC1` RGB rule stand, and so does §4 (`ktx2-software-decode`).
- **Related:**
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (`ImagePixels`, the stored format of decoded pixels),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the texture cache's entries)

## Context and problem statement

Before this record, at `5ba47b8915`:

| Fact | Evidence |
|---|---|
| `Image::from_ktx2` decoded level 0 to RGBA8 on the CPU at construction and kept it for the image's life, even where the device takes the blocks | `crates/flui-painting/src/paint/image.rs:185-209` |
| A level 0 that did not decode became a transparent image of the same size, with no error | `image.rs:197-199` |
| On a device without the format, the texture cache decoded every level again for the upload, all of them before the first `write_texture` | `crates/flui-engine/src/resources/texture_cache.rs:571-583` |
| `Ktx2Image::decode_level_rgba8` returned `None` both for a format the build has no CPU decoder for (`supports_cpu_decode`, `ktx2-software-decode` off) and for blocks `texture2ddecoder` rejects; `texture2ddecoder` 0.1.2 rejects only a buffer shorter than the level, which the parser already refuses | `crates/flui-painting/src/paint/ktx2.rs:136-157,588-617` |
| `Image::data()` was read at run time by the texture cache, the external-texture upload, the display-list fingerprint, `EnvironmentMap::try_from_equirect`, the image cache's byte charge, `Image`'s `Serialize` and the rendering seam's pixel digest | `texture_cache.rs:275-279`, `resources/external_textures.rs:309`, `display_list/fingerprint.rs:456`, `scene3d/radiance.rs:101`, `flui-assets/src/image_cache/loads.rs:2015`, `image.rs:48-56`, `flui-rendering/src/testing/seam.rs:341` |
| `paint::ImageDecodeError` (`TooLarge`, `Malformed`) is the load error of `Image::decode` | `crates/flui-painting/src/paint.rs:31`, `paint/image_decode.rs:39` |

So a 4096² BC7 texture kept a 64 MiB RGBA8 copy that a desktop GPU never reads, and an image this
build could not decode drew as nothing, silently.

The question: what does an image built from KTX2 hold, who decodes it and when, and how is a
failure reported?

## Decision drivers

- **No CPU pixels where the device takes the blocks,** and no resident copy where it does not.
- **A failure is typed and says why:** no decoder in this build, or blocks that do not decode.
- **One owner of a refusal,** so a refused image is not retried every frame.
- **Callers cannot read pixels an image does not have:** the type says which it holds.

## Considered options

1. Keep the eager decode.
2. Decode on first ask into a once-initialised cell of the image, behind a fallible `try_data`.
3. An image holds either pixels or KTX2 blocks, as a typed split. A caller matches on it, and the
   texture cache decodes blocks only for an upload to a device without the format, dropping each
   decoded level after its upload.
4. As 3, but keep the decoded copy in a purgeable CPU cache, as Skia's `SkImage_Lazy` keeps
   decoded pixels in `SkResourceCache` (`src/image/SkImage_Lazy.cpp` on `main`).

## Decision

Chosen option: 3. It holds no CPU pixels for a KTX2 image at all, and the upload already decoded
every level on a device without the format.
- **Option 2:** it keeps the decoded copy for the image's life, makes every pixel-backed image
  answer through a `Result` that cannot fail, and leaves its cell to fill after the asset cache
  has charged the image.
- **Option 4:** the copy is read again only when the texture is uploaded again after an eviction,
  which costs less than holding it.

```rust
// crates/flui-painting/src/paint/image.rs
#[non_exhaustive]
pub enum ImageContent<'a> {
    #[non_exhaustive]
    Pixels { bytes: &'a [u8] },
    Ktx2(&'a Ktx2Image),
}

impl<'a> ImageContent<'a> {
    pub const fn pixel_bytes(self) -> Option<&'a [u8]>;
}

impl Image {
    pub fn content(&self) -> ImageContent<'_>;
}

// crates/flui-painting/src/paint/ktx2.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Ktx2DecodeError {
    NoDecoder { format: Ktx2Format },
    Blocks { level: usize },
    NoLevel { level: usize, levels: usize },
}

impl Ktx2Image {
    pub fn decode_level_rgba8(&self, level: usize) -> Result<Vec<u8>, Ktx2DecodeError>;
}
```

- **An image's allocation is one enum,** decoded pixels with their `ImagePixels` format
  (ADR-0470) or a `Ktx2Image`, and `Image::from_ktx2` decodes nothing. `content()` answers which,
  and `Image::pixels` the format of the pixels: what `Pixels` holds, and `Rgba8` for a KTX2 image,
  whose levels decode to RGBA8. `Pixels` is `#[non_exhaustive]`, so a field joins it without
  breaking a reader's match.
- **`Image::data()` and `Image::ktx2()` are removed** and every caller reads `content()`.
  - **The texture cache** uploads the blocks where the device has the format. Otherwise it decodes
    level 0, creates the texture, and writes each level as it decodes it, so one level's pixels
    live at a time and a format with no decoder is refused before a GPU object exists. A BC1 RGB
    image with a 3-colour block (ADR-0431 §3) takes this path too.
  - **The external-texture upload** takes RGBA8 pixels only: a KTX2 frame is refused with
    `ExternalTextureError::Ktx2Frame` when the slot keeps it, as a frame of the wrong size is.
  - **The fingerprint** hashes the form, then the pixels, or the format, the levels and their
    blocks.
  - **`EnvironmentMap::try_from_equirect`** decodes level 0 for itself and answers
    `EnvironmentMapError::Undecodable(Ktx2DecodeError)` for blocks the build cannot decode.
  - **The image cache** charges a KTX2 entry the blocks of its levels.
  - **The pixel digest** of the rendering seam hashes the format and the blocks.
  - **`Serialize`** writes a KTX2 image as `ktx2`, its container without supercompression, and a
    decoded one as `data` with its format as `pixels`; `Deserialize` reads either and refuses
    both, neither, `pixels` beside `ktx2`, or a container whose size is not the one written beside
    it.
- **A refusal is the texture cache's entry.** A level that does not decode stores a `Refusal` under
  the image's texture key, counts it in `RasterCounters::ktx2_images_refused` and warns once
  (`event = "ktx2_image_refused"`). Every draw that names the key gets
  `TextureLoadError::Refused` and draws nothing, without decoding or warning again. The frame end
  drops a refusal no frame drew since the previous frame end, and the next draw tries once more;
  a `Critical` reclaim drops them all. A refusal holds no texture, so dropping one is not an
  eviction and moves no recording or bind-group epoch. A KTX2 image's key ignores the quality
  that draws it (`TextureKey::with_options`), so one refusal answers draws at every quality.
- **Decoded levels are counted** in `RasterCounters::ktx2_levels_decoded`, context-wide work since
  the previous report as `pipeline_builds` is.
- **The load path is unchanged.** `Image::decode` still answers `paint::ImageDecodeError` for a
  container it cannot read, and a load succeeds for a container whose levels fail only at upload.
- **A KTX2 image with one level** draws that level on either path. A chain for it would need a
  decode the native path avoids, so an asset that wants minification ships its levels.
- **The cost moves.** Level 0's decode moves from the load lane of ADR-0431 to the upload on the
  raster thread, where the levels above it were already decoded.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Bytes a load keeps for a 64² `BC1` container | its 2048 bytes of blocks and under 512 of bookkeeping, not the 16 KiB of RGBA8 | `a_ktx2_image_holds_no_pixels` |
| Decodes of a KTX2 image drawn on a device with its format, over 3 frames at every quality | 0 levels | `a_ktx2_image_on_a_device_with_its_format_is_never_decoded` |
| Decodes per upload on a device without the format | each level once, at any quality, and 0 on later frames | `a_fallback_upload_decodes_each_level_once` |
| Refusals and warnings of an image drawn at two qualities over 100 frames | 1 | `a_broken_ktx2_image_is_refused_once` |
| Bytes the image cache charges a two-level 8² `BC1` entry | 40, its blocks | `the_image_cache_charges_a_ktx2_entry_its_blocks` |

### Consequences

- Good, because a KTX2 image costs only its blocks in memory.
- Good, because a failure says whether the build or the file is at fault.
- Bad, because level 0's decode on a device without the format runs on the raster thread.
- Bad, because a container in a format this build cannot decode loads as a success and is refused
  at its first upload to a device without the format.
- Bad, because every caller of `data()` changed, and a one-level KTX2 image is not mipmapped.

### Confirmation

- `a_ktx2_image_holds_no_pixels`: `content()` of a KTX2 image is `Ktx2`, a load keeps the blocks
  alone, and `Image::from_ktx2` allocates the shared handle only (`painting_it`'s
  `CountingAllocator`).
- `a_ktx2_image_on_a_device_with_its_format_is_never_decoded`: `BC7` and `RGBA8` images on a
  device with `BC`, `Ktx2Work` stays zero.
- `a_fallback_upload_decodes_each_level_once`.
- `a_ktx2_without_a_cpu_decoder_is_refused_no_decoder`: in a build without
  `ktx2-software-decode`, a `BC7` image on a device without `BC` answers
  `Refused(NoDecoder { .. })` and makes no texture; with the feature it decodes both levels.
- `a_broken_ktx2_image_is_refused_once`: an `ASTC` image on a device without `ASTC`, in a build
  without `ktx2-software-decode`. `texture2ddecoder` decodes a corrupt block to some colour and
  never refuses blocks the parser admitted, so `NoDecoder` is the refusal a build meets.
- `a_ktx2_fingerprint_follows_its_blocks`: one changed block or another format changes the
  fingerprint, and equal blocks give equal fingerprints.
- `a_ktx2_image_round_trips_through_serde`.
- `the_image_cache_charges_a_ktx2_entry_its_blocks`.
- `a_ktx2_frame_is_refused_as_an_external_texture`.
- `a_ktx2_equirect_projects_its_decoded_first_level`.
- `a_frame_reports_the_ktx2_levels_it_decoded_and_the_images_it_refused`.

## Pros and cons of the options

### 1. Eager decode

- Good, because `data()` never fails.
- Bad, because the copy lives on every device, and a failure is silent.

### 2. A once-cell behind `try_data`

- Good, because only a caller that asks pays.
- Bad, because the copy then lives for the image's life, and every pixel image answers a `Result`.

### 3. A typed split, with a decode only for the upload

- Good, because no CPU copy is held, and callers see what an image holds.
- Bad, because each caller handles two forms.

### 4. A purgeable decoded cache

- Good, because a second upload does not decode again.
- Bad, because it holds memory for a case that rarely occurs, and adds a cache.
