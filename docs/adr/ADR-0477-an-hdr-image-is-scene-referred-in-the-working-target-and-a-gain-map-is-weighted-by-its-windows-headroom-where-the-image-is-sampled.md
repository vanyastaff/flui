# ADR-0477: An HDR image is scene-referred in the working target, and a gain map is weighted by its window's headroom where the image is sampled

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:**
  [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md) (§3 the working
  space, §5 the headroom `h` and the one tone-map curve),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (§3 decoding into the working encoding),
  [ADR-0474](ADR-0474-an-image-holds-pixels-or-ktx2-blocks-and-a-ktx2-image-decodes-only-for-an-upload-that-needs-it.md)
  (`ImageContent`),
  [ADR-0422](ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md) (`decode_at`),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger),
  [ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md)
  and
  [ADR-0472](ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md)
  (copies of a window's image)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| The working target holds extended sRGB encoding with SDR white at `1.0`, and blends there | ADR-0256 §3; `crates/flui-engine/src/surface/color.rs:56-70` |
| An `Hdr` or `WideGamut` window's blit tone-maps the brightest linear channel above `1.0` toward `h`, hue-preserving; an SDR window has no blit and its 8-bit target clamps each channel | ADR-0256 §5; `shaders/effects/present_transform.wgsl:64-78`; `surface/color.rs:56-61` |
| `h` is read when the surface is configured: the display's report, the potential EDR headroom on Apple, the highest HDR/SDR ratio on Android, else 4 | ADR-0256 §5; `surface/color.rs:17,321-368`; `crates/flui-native/src/display/android.rs:83-107` |
| `Image::decode` reads an ICC profile through `image` and converts it with `moxcms` into extended sRGB, stored as `Rgba16Float` where it leaves sRGB; `image` exposes no `cICP`, so a PNG tagged only by `cICP` decodes as sRGB | `crates/flui-painting/src/paint/image_decode.rs`, `paint/image_profile.rs`; ADR-0470 §3; `docs/gaps.md` |
| An image is sampled by `texture_instanced.wgsl` (with its image-filter and YUV variants), `image_shader.wgsl` and the 3D materials; the texture cache uploads `Rgba8Unorm`, and `Rgba16Float` outside the atlas for an image wider than sRGB | `crates/flui-engine/src/shaders.rs:282-379`; `resources/texture_cache.rs:28-32` |
| `png` 0.18.1 exposes `cICP`, `mDCv` and `cLLi` | `png` `src/common.rs:689-693` |
| `zune-jpeg` 0.5.15 exposes the ISO 21496-1 APP2 payloads, the MPF segment and its offset, and the XMP packet | `zune-jpeg` `src/decoder.rs:756,970-1004`, `src/headers.rs:600-661` |
| `moxcms` 0.8.1 has the PQ and HLG transfer functions and reads an ICC `cicp` tag | `moxcms` `src/cicp.rs:369-400,552-563`, `src/profile.rs:928` |

Two kinds of HDR image reach an application:
- **Scene-referred images:** PQ or HLG, as a PNG with `cICP` or a profile with a `cicp` tag.
- **Gain-map images:** a base and a gain map whose rendition depends on the display's headroom. This
  is a JPEG under ISO 21496-1 or Android's Ultra HDR (XMP `hdrgm`).

The question: how is each decoded, what does the working target hold, and what depends on the
window?

## Decision drivers

- **The working target keeps one meaning.** Blending, opacity, filters, MSAA resolves and copies
  of a window's image act on scene-referred values relative to SDR white. ADR-0256 §5's curve
  stays the only tone map.
- **The rule lives where an image is sampled,** so every consumer shows the same pixel.
- **A recording holds no headroom,** and every copy that does hold `h` is named.
- **Untrusted input is bounded** before decoding; one failed piece keeps the rest.

## Considered options

1. Leave HDR images as SDR.
2. Decode PQ and HLG scene-referred, apply a gain map at its window's `h` where the image is
   sampled, and let ADR-0256 §5's curve map everything.
3. Fit an HDR image to `h` at its draw, and write the inverse of the blit's curve.
4. Apply the gain map at decode or into a per-window texture cache keyed by `h`.

## Decision

Chosen option: 2.
- **Option 3:** the inverse curve reaches values near 100 for `h` = 4. Every blend, edge, blur and
  layer after the draw then mixes in a warped domain, and the blit shows bright fringes.
- **Option 4:** it costs a full texture per image and headroom, and a shared image is bound to one
  window or duplicated per window. Since the weight changes only when `h` does, it saves one sample
  and about 20 operations per pixel. That is not worth the memory.
- **Option 1:** it discards the gain maps and shows PQ photos as SDR.

Skia weights a gain map by the destination's HDR ratio at draw time, in the gain map's own
colour space (`src/shaders/SkGainmapShader.cpp:124-133` on `main`).

```rust
// flui-painting
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ImageRange {
    Sdr,
    /// PQ or HLG, decoded into the working encoding relative to 203-nit white (BT.2408).
    Hdr,
    /// A base and its gain map (ISO 21496-1).
    GainMapped(GainMap),
}

#[derive(Clone, Debug, PartialEq)]
pub struct GainMap {
    pub pixels: GainMapPixels,          // one or three channels, R8 or Rgba8, sides ≤ the base's
    pub metadata: GainMapMetadata,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct GainMapMetadata {
    pub gain_min: [f32; 3],             // log2, per channel
    pub gain_max: [f32; 3],
    pub gamma: [f32; 3],
    pub offset_base: [f32; 3],
    pub offset_alternate: [f32; 3],
    pub headroom_base: f32,             // log2
    pub headroom_alternate: f32,        // log2
    pub base_is_hdr: bool,
    pub math_in_base_space: bool,       // else the alternate's primaries, per ISO 21496-1
}

impl Image {
    pub fn range(&self) -> &ImageRange;
}
```

### §1. Decoding

The rule is in `Image::decode_at`, which `Image::decode` calls, so every decode follows it.

- **PNG** is decoded by `png` directly; `image` keeps JPEG's fallback, GIF and the formats ADR-0474
  adds.
  - A `cICP` chunk, or an ICC profile whose `cicp` tag, names PQ or HLG with BT.2020 or BT.709
    primaries makes the image `Hdr`.
  - `moxcms` converts PQ to linear light over 203 nits. HLG takes the BT.2100 OOTF for a 1000-nit
    nominal peak (system gamma 1.2) first.
  - The result is encoded into extended sRGB as `Rgba16Float`, negative channels kept.
  - Other `cICP` values and ICC follow ADR-0470 §3, which this record narrows: CICP is read, and
    PNG does not go through `image`.
- **JPEG** is decoded by `zune-jpeg`.
  - An ISO 21496-1 payload, else an XMP `hdrgm` packet, gives the metadata.
  - The MPF entry it names must lie inside the file and decode to a JPEG whose sides are at most
    the base's.
  - A payload over 64 KiB, a value out of range, a failed or panicking decode of the map (under
    `flui_foundation::panic::catch`), or a map whose size overflows the budget, keeps the base as
    `Sdr` and logs `image_gain_map_refused` at `warn`.
  - The base and the map count together against `MAX_DECODED_IMAGE_BYTES`.
  - `decode_at` scales the map by the base's factor.
- **KTX2** carries no gain map. AVIF, HEIF and JPEG XL wait on a decoder in the build, and
  `docs/gaps.md` names them.
- **Pixel access.** `Image::content()` (ADR-0474) gives the base's pixels; `range()` gives the
  rest. An image's identity covers both.

### §2. Sampling

- **One include.** Every shader that samples an `Image` reads it through one WGSL function,
  `image_sample`, in `shaders/include/image_sample.wgsl`: the texture draws, the image filters, the
  image shader and the 3D materials.
- **`h` is a frame uniform,** and it is the same value the blit's parameters carry: the slot's
  configured `OutputTransform::headroom` (`1` with no blit). It is written once per frame by the
  slot.
- **For `GainMapped`.**
  - Following ISO 21496-1, the weight is `W = clamp((log2 h − headroom_base) /
    (headroom_alternate − headroom_base), 0, 1)`, negated for an HDR base.
  - The map is applied per channel in linear light, with its gamma and offsets, in the space
    `math_in_base_space` names, and the result is re-encoded.
  - At `W = 0` the base is returned unsampled.
  - The texture cache uploads the map as a second plane of the image's entry, under the same key,
    charged to the ledger with it. A draw whose map is not resident draws the base and counts
    `gain_maps_missing`.
- **For `Hdr` at `h = 1`.** The texel takes ADR-0256 §5's curve with `h = 1`, a hue-preserving
  clamp of the peak, so an SDR window does not clamp per channel. On an HDR window the texel is
  returned as it is, and the blit maps it.
- **What does not depend on `h`.** The recording, the chunk IR (ADR-0304) and the recording
  cache hold neither `h` nor `W`.

### §3. Copies that hold `h`

A change of `h` happens at a reconfigure, which owes a full frame. With it the slot drops what holds
a gain-mapped image's pixels at the old `h`:
- the retained image, which is redrawn;
- the raster caches;
- ADR-0473's scene images.

A snapshot (ADR-0472) is of the retained image at the `h` of its frame, converted to 8-bit sRGB.
Tracking the display's current headroom, rather than the maximum it reports at configure, is
ADR-0256 §5's question, and `docs/gaps.md` already names it.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A PQ ramp 0..1000 nits | each texel `nits/203` within 0.5%, encoded | `a_pq_image_decodes_relative_to_203_nits` |
| An HLG ramp | the OOTF at 1000 nits, then the PQ path, within 0.5% | `an_hlg_image_applies_its_ootf` |
| A PQ image sampled at `h = 1` | no channel above `1.0`, hue within 1° of the source | `an_hdr_image_keeps_its_hue_on_an_sdr_window` |
| One Ultra HDR JPEG and one ISO 21496-1 JPEG with a one-channel map, at `h` 1, 2 and their alternate headroom | base within 1/255; the rendition at `W` within 1% of the metadata's formula | `a_gain_map_is_weighted_by_the_headroom` |
| A gain-mapped image at 50% opacity over black | half the opaque result within 1% | `a_translucent_gain_mapped_image_blends_scene_referred` |
| An MPF offset past the end, a map larger than its base, a panic in the map's decode, a 65 KiB payload | base alone, `Sdr`, logged | `a_refused_gain_map_keeps_its_base` |
| A recording drawn at `h` 2, then 4 | one recording, two results, the slot's caches dropped | `a_change_of_headroom_drops_the_slots_copies` |
| A 4096x4096 gain-mapped draw against the plain draw, on the CI GPU | at most 1.3x the plain draw's GPU time | `perf: gain_mapped_image_draw` |

The tests run in `flui-engine` with a context whose surface colour is built from a `DisplayColor`
carrying a `Headroom`, as `gpu_context/tests.rs:3018` does. The headless host has no blit, and its
`h` is 1.

### Consequences

- Good, because PQ, HLG and gain-map photos show on SDR and HDR windows, and every blend and filter
  keeps the working target's one meaning.
- Good, because one texture set serves every window.
- Bad, because a gain-mapped sample costs a second fetch and per-channel arithmetic.
- Bad, because the blit's curve, not the image's mastering peak, decides how highlights compress
  on an HDR window, and the gain map's rendition above `1.0` is compressed by it like any other
  value.
- Bad, because PNG gains a direct decode path beside `image`'s.

### Confirmation

The targets' tests and perf scenario, and the parity rows for an HDR display (Windows), an EDR
display (macOS) and an Ultra HDR capable Android device, none run yet.

## Pros and cons of the options

### 1. SDR only

- Good, because nothing is added.
- Bad, because HDR photos are dull, and gain maps are discarded.

### 2. Scene-referred, gain map weighted where sampled

- Good, because the working target keeps one meaning, and one texture set is used.
- Bad, because there is a second fetch per gain-mapped sample, and the blit's curve ignores the
  mastering peak.

### 3. Display-referred at draw through the inverse curve

- Good, because it uses the mastering peak.
- Bad, because every operation after the draw mixes warped values.

### 4. Gain map at decode, or a per-headroom texture

- Good, because the sample is plain.
- Bad, because it costs a texture per headroom, and binds a shared image to a window.
