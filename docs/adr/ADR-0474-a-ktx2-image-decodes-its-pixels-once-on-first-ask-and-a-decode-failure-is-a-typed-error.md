# ADR-0474: A KTX2 image decodes its pixels once, on first ask, and a decode failure is a typed error

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0422](ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md)
  (decoded images; the engine gives one its mip chain at `Medium` and `High`, `resources/mipmap.rs`),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (`Image::pixels()` names the stored format)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| `Image::from_ktx2` decodes level 0 to RGBA8 on the CPU at construction, even when the device takes the blocks as they are | `crates/flui-painting/src/paint/image.rs:185-209` |
| A level 0 that does not decode becomes a transparent image of the same size, with no error | `image.rs:197-199` |
| The texture cache decodes every level again on a device without the format | `crates/flui-engine/src/resources/texture_cache.rs:571-583` |
| `Image::data()` returns `&[u8]`, and its callers are the texture cache, the glyph atlas, the display-list fingerprint, the scene radiance, the Wayland client frame, `flui-assets` and `flui-testing` | `image.rs:251-253`; `rg '\.data\(\)'` over `crates/` |
| The fingerprint hashes the pixels when it does not compare by allocation | `crates/flui-painting/src/display_list/fingerprint.rs:450-460` |

So a 4096² BC7 texture costs a 64 MiB RGBA8 copy that nothing reads on a desktop GPU, and a
broken one draws as nothing.

The question: when does a KTX2 image produce RGBA8 pixels, and how does a caller learn that it
cannot?

## Decision drivers

- **No CPU decode where the device takes the blocks.**
- **At most one decode per image.**
- **A failure is typed,** never a transparent stand-in.
- **The image stays `Send + Sync`,** since encode workers read it (ADR-0432).

## Considered options

1. Keep the eager decode.
2. Decode on first ask into a once-initialised cell of the image, and return a `Result`.
3. Never decode in `flui-painting`: the engine decodes for upload, and a caller that needs bytes
   decodes for itself.
4. Decode eagerly on a background thread at construction.

## Decision

Chosen option: 2. It decodes only for a caller that asks, once, and every caller gets the same
answer. Option 3 decodes once per caller and leaves the failure to each. Option 4 still spends the
memory on every desktop GPU.

```rust
// crates/flui-painting/src/paint/image.rs
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageDecodeError {
    #[error("KTX2 level {level} in {format:?} does not decode")]
    Ktx2Level { level: usize, format: Ktx2Format },
}

impl Image {
    /// The stored pixels, decoded on first ask for an image built from KTX2.
    pub fn try_data(&self) -> Result<&[u8], ImageDecodeError>;
}
```

- **Storage.** An image built from KTX2 keeps its blocks and a
  `std::sync::OnceLock<Result<Box<[u8]>, ImageDecodeError>>`. The first `try_data` decodes level
  0, and every later call returns the stored answer. An image built from pixels answers them
  directly.
- **`data()` is removed.** Each caller moves to `try_data` in the same change. On an error, the
  glyph atlas and the radiance builder skip the image and count `images_undecodable`; the Wayland
  frame draws no icon.
- **The texture cache.** It uploads the blocks where the device has the format. Elsewhere it takes
  level 0 from `try_data` and decodes only levels 1 and up. An error refuses the image once per
  image, counted under `images_undecodable` and warned once per image, and the draw that named
  it draws nothing.
- **A KTX2 image with one level.** On the RGBA8 path it gets the chain `resources/mipmap.rs`
  builds for any decoded image, at `Medium` and `High`.
- **The fingerprint.** A KTX2 image is hashed by its format, its levels and their blocks, never by
  decoded pixels.

### Consequences

- Good, because a desktop GPU never holds the RGBA8 copy.
- Good, because a broken texture is an error a caller can see.
- Bad, because the first `try_data` on a large image decodes on the thread that asked, which may
  be the frame's.
- Bad, because every caller of `data()` changes.

### Confirmation

- `a_ktx2_image_on_a_device_with_its_format_is_never_decoded`: the image's cell stays empty after
  upload and draw.
- `a_ktx2_image_decodes_level_zero_once`: two `try_data` calls and one fallback upload decode level
  0 once.
- `a_broken_ktx2_level_is_a_typed_error`: `try_data` returns `Ktx2Level`, and the frame counts
  `images_undecodable` once.
- `a_single_level_ktx2_image_gets_its_chain`: minified to a quarter at `Medium`, it reads the
  average.
- `a_ktx2_fingerprint_reads_no_decoded_pixels`.

## Pros and cons of the options

### 1. Eager decode

- Good, because `data()` never fails.
- Bad, because of the memory on every device and a silent transparent stand-in.

### 2. Decode once on first ask

- Good, because only a caller that needs pixels pays, once.
- Bad, because the first ask pays the decode on its thread.

### 3. Decode per caller

- Good, because `flui-painting` holds no cache.
- Bad, because each caller decodes and handles failure on its own.

### 4. Background decode

- Good, because no caller waits.
- Bad, because the memory is spent where nothing reads it, and it adds a thread.
