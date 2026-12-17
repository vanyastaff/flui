# ADR-0477: An HDR image draws display-referred to its window's headroom, through the inverse of the presentation curve

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:**
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (the working encoding, ICC at decode, the PQ white),
  [ADR-0444](ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md)
  (a second plane sampled in place),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| The working target holds extended sRGB encoding with SDR white at `1.0`; an `Hdr` or `WideGamut` window converts it in a blit | `crates/flui-engine/src/surface/color.rs:56-70,200-240` |
| The blit compresses the brightest channel above `1.0` toward the window's headroom by `1 + r·x/(1+x)`, `r = headroom − 1`, `x = (peak − 1)/r`; an SDR window has no blit | `crates/flui-engine/src/shaders/effects/present_transform.wgsl:64-78` |
| The window's headroom comes from the display's report, else 4 | `surface/color.rs:17,321-368` |
| `Image::decode` reads ICC (ADR-0470) and no CICP: `image` 0.25.10 does not expose it | `crates/flui-painting/src/paint/image_decode.rs`; `docs/gaps.md` |
| `png` 0.18.1 exposes `cICP`, `mDCv` and `cLLi`, and `set_ignore_iccp_chunk` | `png` `src/common.rs:689-693`, `src/decoder/mod.rs:280` |
| `zune-jpeg` 0.5.15 exposes the ISO 21496-1 APP2 payloads (`gain_map_info`), the MPF segment and its offset, and the XMP packet | `zune-jpeg` `src/decoder.rs:756,970-1004`, `src/headers.rs:600-661` |
| `moxcms` 0.8.1 has the PQ and HLG transfer functions and reads an ICC `cicp` tag | `moxcms` `src/cicp.rs:369-400,552-563`, `src/profile.rs:928` |
| No AVIF, HEIF or JPEG XL decoder is in the build | `Cargo.toml` (`image` features `png`, `jpeg`, `gif`) |

Two kinds of HDR image reach an application:
- **Scene-referred images:** a PQ or HLG image (a PNG with `cICP`, or a profile with a `cicp`
  tag).
- **Gain-map images:** an SDR base with a gain map, whose rendition depends on the display's
  headroom. This is a JPEG under ISO 21496-1 or Android's Ultra HDR (the XMP `hdrgm` form).

The question: how is each decoded, and how does it draw on windows of different headroom, the SDR
window included?

## Decision drivers

- **The image looks as authored on every window.** A gain-map image on an SDR window is its SDR
  base. A PQ highlight on an SDR window is compressed, not clipped.
- **The presentation compresses once.** A value an image draw has already fitted to the headroom
  is not compressed again by the blit.
- **A recording holds no headroom.** The headroom is a frame's input, so a kept recording stays
  valid when the headroom changes.
- **Untrusted input is bounded** before decoding: MPF offsets, metadata and the gain map's size.

## Considered options

1. Leave HDR images as SDR (no PQ, HLG or gain maps).
2. Decode to scene-referred values and let the blit's curve do all compression.
3. Apply the gain map at decode, at the headroom of the first window that asks.
4. Draw an HDR image display-referred to the window's headroom, and write it through the inverse of
   the blit's curve.

## Decision

Chosen option: 4.
- **Option 2:** it hard-clips on an SDR window, which has no blit, and it ignores the image's
  mastering peak.
- **Option 3:** it ties a shared image to one window, and it re-decodes when the headroom changes.
  macOS changes headroom with brightness.
- **Option 1:** it leaves PQ photos dull and wastes the gain maps.

Skia applies a gain map at draw time with a weight taken from the destination's HDR ratio
(`src/shaders/SkGainmapShader.cpp:124-133` on `main`). Android's HWUI does too, with the
`Gainmap` of an Android 14 `Bitmap`.

```rust
// flui-painting
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ImageRange {
    Sdr,
    /// Scene-referred PQ or HLG, decoded relative to the 203-nit reference white (BT.2408).
    Hdr { content_peak: f32 },
    /// An SDR or HDR base and a gain map (ISO 21496-1).
    GainMapped(GainMapMetadata),
}

impl Image {
    pub fn range(&self) -> ImageRange;
    pub fn gain_map(&self) -> Option<&GainMapPixels>;
}
```

### §1. Decoding

- **PNG.** A PNG is decoded by `png` directly, with `image` keeping the other formats, so `cICP`,
  `mDCv` and `cLLi` are read.
- **PQ.** A PQ image is converted by `moxcms` from BT.2100 to linear light over 203 nits, then into
  extended sRGB encoding as `Rgba16Float`.
- **HLG.** An HLG image has the BT.2100 OOTF applied for a nominal peak of 1000 nits (system gamma
  1.2), then the same conversion.
- **The content peak.** `content_peak` is `cLLi`'s maximum content light level, else the `mDCv`
  peak, else 1000 nits, each over 203.
- **ICC.** A profile whose `cicp` tag names PQ or HLG takes the same path.
- **JPEG.** A JPEG is decoded by `zune-jpeg`.
  - Where an ISO 21496-1 payload or an XMP `hdrgm` packet names a gain map, the MPF entry it points
    to is checked to lie inside the file and is decoded as the gain map.
  - The gain map's sides must be at most the base's, and the base, the gain map and the metadata
    count together against `MAX_DECODED_IMAGE_BYTES`.
  - A malformed or missing piece decodes the base alone, at `ImageRange::Sdr`, and logs
    `image_gain_map_refused` at `warn`.
- **The `iCCP` path.** It is read through `png` with its inflation bounded by the decode's limit;
  the code that builds this closes the `docs/gaps.md` item about `iCCP`.

### §2. Drawing

- **The headroom is a frame uniform.** `H` is the window's headroom, `1` on an SDR window, and a
  change of `H` damages the window.
- **A display-referred value `d`** is computed in the image draw:
  - For `Hdr`, the BT.2390 EETF maps `0..content_peak` to `0..H·0.98`, and is the identity where
    `content_peak ≤ H`.
  - For `GainMapped`, the weight `W` is Skia's: `0` at or below the metadata's SDR ratio, `1` at or
    above its HDR ratio, log-linear between, and reversed for an HDR base. The gain map is applied
    at `W`, sampled in place as ADR-0444 samples a chroma plane. At `W = 0` with an SDR base, the
    draw is the plain texture draw.
- **The write.** The draw writes `f⁻¹(d)`, where `f` is the blit's curve for `H`: for `d > 1`, it
  writes `1 + r·y/(1−y)` with `y = (d−1)/r`. The blit then shows `d`, and on an SDR window `f` is
  the identity.
- **No per-image cache.** The draw keeps no image per headroom: the same textures serve every
  window.

### §3. What stays outside

- AVIF, HEIF and JPEG XL, and their CICP and gain maps, wait on a decoder in the build, and
  `docs/gaps.md` names them.
- A gain map in a PNG has no standard container and is not read.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A PQ ramp to 1000 nits drawn at `H` 1, 2.5 and 8 and read back through the blit | `d` within 1% of the EETF at each `H`, and no channel above `H` | `a_pq_image_draws_display_referred_at_each_headroom` |
| An Ultra HDR JPEG on an SDR window | equal to its base within 1/255 | `a_gain_mapped_image_is_its_base_on_an_sdr_window` |
| The same image at its HDR ratio | within 1% of its HDR rendition | `a_gain_mapped_image_reaches_its_rendition_at_its_ratio` |
| An HLG image | the OOTF at 1000 nits, then the PQ path | `an_hlg_image_applies_its_ootf` |
| An MPF offset past the end, a gain map larger than its base, a truncated payload | base alone, `Sdr`, logged | `a_malformed_gain_map_decodes_its_base` |
| A recording drawn at `H` 2, then at 4 | one recording, two results | `a_recording_holds_no_headroom` |

### Consequences

- Good, because PQ, HLG and gain-map photos show as authored on SDR and HDR windows alike, with one
  texture set per image.
- Good, because the blit's curve stays the only one for the rest of the frame, and HDR images are
  exact through it.
- Bad, because a change of headroom repaints the window, and macOS changes it with brightness.
- Bad, because PNG gains a direct decode path beside `image`'s.

### Confirmation

The targets' tests, run against the Linux CI host's headless target with `H` set by the test, and
parity rows for an HDR display (Windows), an EDR display (macOS) and an Android device with Ultra
HDR, none run yet.

## Pros and cons of the options

### 1. SDR only

- Good, because nothing is added.
- Bad, because HDR photos are dull, and gain maps are discarded.

### 2. Scene-referred through the blit

- Good, because it is simple.
- Bad, because it clips on an SDR window and ignores the mastering peak.

### 3. Gain map at decode

- Good, because the draw is a plain texture draw.
- Bad, because it binds a shared image to one headroom and re-decodes on a change.

### 4. Display-referred at draw

- Good, because it is exact on every window, from one texture set.
- Bad, because there is a second texture and a uniform per gain-mapped draw, and repaints on a
  headroom change.
