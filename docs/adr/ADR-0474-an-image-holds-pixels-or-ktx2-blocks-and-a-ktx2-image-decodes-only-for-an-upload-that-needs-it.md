# ADR-0474: An image holds pixels or KTX2 blocks, and a KTX2 image decodes only for an upload that needs it

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0431](ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md)
  (§3: a KTX2 container decodes as an encoded image; §4: `ktx2-software-decode`),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (`ImagePixels`, the stored format of decoded pixels),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the texture cache's entries)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| `Image::from_ktx2` decodes level 0 to RGBA8 on the CPU at construction and keeps it for the image's life, even where the device takes the blocks | `crates/flui-painting/src/paint/image.rs:185-209` |
| A level 0 that does not decode becomes a transparent image of the same size, with no error | `image.rs:197-199` |
| On a device without the format, the texture cache decodes every level again for the upload and drops them after `write_texture` | `crates/flui-engine/src/resources/texture_cache.rs:571-583` |
| `Ktx2Image::decode_level_rgba8` returns `None` both for a format this build has no CPU decoder for (`supports_cpu_decode`, `ktx2-software-decode` off) and for blocks `texture2ddecoder` rejects | `crates/flui-painting/src/paint/ktx2.rs:136-157,588-617` |
| `Image::data()` is read at run time by the texture cache, the external-texture upload, the display-list fingerprint, `EnvironmentMap::try_from_equirect`, the image cache's byte charge, `Image`'s `Serialize` and the rendering seam's pixel digest | `texture_cache.rs:275-279`, `resources/external_textures.rs:309`, `display_list/fingerprint.rs:456`, `scene3d/radiance.rs:101`, `flui-assets/src/image_cache/loads.rs:2015`, `image.rs:48-56`, `flui-rendering/src/testing/seam.rs:341` |
| `paint::ImageDecodeError` (`TooLarge`, `Malformed`) is the load error of `Image::decode` | `crates/flui-painting/src/paint.rs:31`, `paint/image_decode.rs:39` |

So a 4096² BC7 texture keeps a 64 MiB RGBA8 copy that a desktop GPU never reads, and a broken one
draws as nothing.

The question: what does an image built from KTX2 hold, who decodes it and when, and how is a
failure reported?

## Decision drivers

- **No CPU pixels where the device takes the blocks,** and no resident copy where it does not.
- **A failure is typed and says why:** no decoder in this build, or blocks that do not decode.
- **One owner of a refusal,** so a broken image is not retried every frame.
- **Callers cannot read pixels an image does not have:** the type says which it holds.

## Considered options

1. Keep the eager decode.
2. Decode on first ask into a once-initialised cell of the image, behind a fallible `try_data`.
3. An image holds either pixels or KTX2 blocks, as a typed split. A caller matches on it, and the
   texture cache decodes blocks only for an upload to a device without the format, dropping the
   decoded levels after the upload.
4. As 3, but keep the decoded copy in a purgeable CPU cache, as Skia's `SkImage_Lazy` keeps
   decoded pixels in `SkResourceCache` (`src/image/SkImage_Lazy.cpp` on `main`).

## Decision

Chosen option: 3. It holds no CPU pixels for a KTX2 image at all, and the upload already decodes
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
    Pixels { format: ImagePixels, bytes: &'a [u8] },
    Ktx2(&'a Ktx2Image),
}

impl Image {
    pub fn content(&self) -> ImageContent<'_>;
}

// crates/flui-painting/src/paint/ktx2.rs
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ktx2DecodeError {
    #[error("{format:?} has no CPU decoder in this build (`ktx2-software-decode`)")]
    NoDecoder { format: Ktx2Format },
    #[error("KTX2 level {level} does not decode")]
    Blocks { level: usize },
}

impl Ktx2Image {
    pub fn decode_level_rgba8(&self, level: usize) -> Result<Vec<u8>, Ktx2DecodeError>;
}
```

- **`Image::data()` is removed** and every caller moves to `content()`.
  - **The texture cache** uploads the blocks where the device has the format, and otherwise
    decodes each level for the upload. A BC1 RGB image with a 3-colour block (ADR-0431 §3) takes
    this path too.
  - **The external-texture upload** takes pixels only; a KTX2 frame is refused with its error, as
    a frame of the wrong size is today.
  - **The fingerprint** hashes the format, the levels and their blocks of a KTX2 image.
  - **`EnvironmentMap::try_from_equirect`** decodes level 0 for itself, and returns the decode
    error inside its own `EnvironmentMapError`.
  - **The image cache** charges a KTX2 entry for its blocks.
  - **The pixel digest** of the rendering seam hashes the blocks.
  - **`Serialize`** writes a KTX2 image as its container bytes, and `Deserialize` reads either
    form.
- **A refusal is the texture cache's entry.** A failed decode stores a refused entry under the
  image's texture key. It is counted under `ktx2_images_refused` in the frame report and warned
  once per entry, the draws that name it draw nothing, and it ages out and is evicted like any
  entry (ADR-0461). The next draw after that eviction tries once more.
- **The load path is unchanged.** `Image::decode` still answers `paint::ImageDecodeError` for a
  container it cannot read, and a load succeeds for a container whose blocks fail only at upload.
- **A KTX2 image with one level** draws that level on either path. A chain for it would need a
  decode the native path avoids, so an asset that wants minification ships its levels.
- **The cost moves.** Level 0's decode moves from the load lane of ADR-0431 to the upload on the
  raster thread, where the levels above it are already decoded today.

### Targets

| Target | Bar | Held by |
|---|---|---|
| CPU pixel bytes held by a KTX2 `Image` | 0 | `a_ktx2_image_holds_no_pixels` |
| Decodes of a KTX2 image drawn on a device with its format | 0 levels | `a_ktx2_image_on_a_device_with_its_format_is_never_decoded` |
| Decodes per upload on a device without the format | each level once | `a_fallback_upload_decodes_each_level_once` |
| Decode attempts of a broken image over 100 frames | 1 | `a_broken_ktx2_image_is_refused_once` |

### Consequences

- Good, because a KTX2 image costs only its blocks in memory.
- Good, because a failure says whether the build or the file is at fault.
- Bad, because level 0's decode on a device without the format runs on the raster thread.
- Bad, because a container whose blocks do not decode loads as a success and fails at its first
  upload.
- Bad, because every caller of `data()` changes, and a one-level KTX2 image is not mipmapped.

### Confirmation

- `a_ktx2_image_holds_no_pixels`: `content()` of a KTX2 image is `Ktx2`, and the image allocates no
  pixel buffer (a `CountingAllocator` test).
- `a_ktx2_image_on_a_device_with_its_format_is_never_decoded`: `ktx2_levels_decoded` in the frame
  report stays 0.
- `a_fallback_upload_decodes_each_level_once`.
- `a_ktx2_without_a_cpu_decoder_is_refused_no_decoder`: in a build without
  `ktx2-software-decode`, a BC7 image on a device without BC answers `NoDecoder`.
- `a_broken_ktx2_image_is_refused_once`: corrupt ASTC blocks under `ktx2-software-decode`.
- `a_ktx2_fingerprint_follows_its_blocks`: one changed block changes the fingerprint, and equal
  blocks give equal fingerprints.
- `a_ktx2_image_round_trips_through_serde`.
- `the_image_cache_charges_a_ktx2_entry_its_blocks`.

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
