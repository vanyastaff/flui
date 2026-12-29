# ADR-0477: An HDR image is scene-referred in the working target, and a gain map is weighted by its window's headroom where the image is sampled

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-17
- **Related:**
  [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md) (§3 the working
  space, §5 the headroom `h` and the one tone-map curve),
  [ADR-0470](ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)
  (§3 decoding into the working encoding),
  [ADR-0422](ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md) (`decode_at`),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger),
  [ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md)
  and
  [ADR-0472](ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md)
  (copies of a window's image)
- **Superseded-by:** [ADR-0501](ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)
  for §2 only for a range applied to each texel before it is filtered, in an image draw and an image
  shader: it applies to the interpolated colour
- **Revised:** 2026-12-23 (§2, "One include": the 2D shaders interpolate before they call it, ADR-0501 §4)
- **Revised:** 2026-12-29 (§2, "One include": the 3D shaders hand it a premultiplied colour too, ADR-0501 §1)

## Context and problem statement

Before this record:

| Fact | Evidence |
|---|---|
| The working target holds extended sRGB encoding with SDR white at `1.0`, and blends there | ADR-0256 §3; `crates/flui-engine/src/surface/color.rs` |
| An `Hdr` or `WideGamut` window's blit tone-maps the brightest linear channel above `1.0` toward `h`, hue-preserving; an SDR window has no blit and its 8-bit target clamps each channel | ADR-0256 §5; `shaders/effects/present_transform.wgsl` |
| `h` is read when the surface is configured: the display's report, the potential EDR headroom on Apple, the highest HDR/SDR ratio on Android, else 4 | ADR-0256 §5; `surface/color.rs`; `crates/flui-native/src/display/android.rs` |
| `Image::decode` read an ICC profile through `image` and converted it with `moxcms` into extended sRGB, stored as `Rgba16Float` where it leaves sRGB; `image` exposes no `cICP`, so a PNG tagged only by `cICP` decoded as sRGB | ADR-0470 §3 |
| An image is sampled by `texture_instanced.wgsl` (with its image-filter, isolation and YUV variants), `image_shader.wgsl` and the 3D materials | `crates/flui-engine/src/shaders.rs` |
| `png` 0.18.1 exposes `cICP`, `mDCv` and `cLLi` | `png` `src/common.rs` |
| `zune-jpeg` 0.5.15 exposes the ISO 21496-1 APP2 payloads, the MPF segment and its offset, and the XMP packet | `zune-jpeg` `src/decoder.rs`, `src/headers.rs` |
| `moxcms` 0.8.1 reads an ICC `cicp` tag; the PQ and HLG curves it builds from code points are 1024-entry tables, its HLG raises each channel to the system gamma, and its own PQ and HLG profiles state a BT.709 matrix and a narrow range | `moxcms` `src/cicp.rs`, `src/gamma.rs`, `src/defaults.rs` |
| ICC's `cicp` tag holds an RGB profile's matrix at zero; its range is often full and may be narrow | ICC, "ICC.1 CICP tag" |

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

Skia weights a gain map by the destination's HDR ratio at draw time
(`src/shaders/SkGainmapShader.cpp` on `main`).

```rust
// flui-painting, `paint`
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum ImageRange {
    #[default]
    Sdr,
    /// PQ or HLG, decoded into the working encoding relative to 203-nit white (BT.2408).
    Hdr,
    /// A base and its gain map (ISO 21496-1).
    GainMapped(GainMap),
}

pub struct GainMap { /* GainMapPixels, GainMapMetadata */ }
impl GainMap {
    pub fn try_new(pixels: GainMapPixels, metadata: GainMapMetadata) -> Result<Self, InvalidGainMap>;
}

pub struct GainMapPixels { /* width, height, GainMapChannels::{One, Three}, bytes */ }

#[non_exhaustive]
pub struct GainMapMetadata {
    pub gain_min: [f32; 3],             // log2, per channel
    pub gain_max: [f32; 3],
    pub gamma: [f32; 3],
    pub offset_base: [f32; 3],
    pub offset_alternate: [f32; 3],
    pub headroom_base: f32,             // log2
    pub headroom_alternate: f32,        // log2
}

impl Image {
    pub fn range(&self) -> &ImageRange;
    /// A new identity; a map larger than the base is refused.
    pub fn try_with_range(self, range: ImageRange) -> Result<Self, InvalidGainMap>;
}
```

`GainMapMetadata` holds every value finite and in range (log2 gains and headrooms within 16,
offsets within 1, gamma in `(0, 16]`, `gain_min ≤ gain_max`, the two headrooms apart); `try_new`
and the serde form refuse the rest. The gain applies in the working space's linear sRGB: a map in
the alternate's primaries is refused at decode, and for one in the base's primaries the two agree
where its channels share their metadata.

### §1. Decoding

The rule is in `Image::decode_at`, which `Image::decode` calls, so every decode follows it.

- **PNG** is decoded by `png` directly; `image` keeps JPEG, GIF and the other formats.
  - The `iCCP` chunk is found and inflated by FLUI, bounded at 1 MiB as it inflates
    (`fdeflate::decompress_to_vec_bounded`); `png`'s own inflation of the chunk is turned off.
  - A `cICP` chunk wins over the profile. One, or a profile's `cicp` tag, naming PQ or HLG over
    BT.709, Display P3 or BT.2020 primaries, full range and an RGB matrix, makes the image `Hdr`.
    The tag is read with the matrix and range it states: one that names PQ or HLG with another
    matrix or a narrow range (as `moxcms`'s own profiles do) is logged as `image_profile_refused`,
    and the profile's curves decide.
  - PQ converts to linear light over 203 nits. HLG takes the BT.2100 inverse OETF, then the OOTF of
    ITU-R BT.2100 Table 5 (`F_D = α · Y_S^(γ−1) · E`) for a 1000-nit nominal peak (system gamma
    1.2), over 203 nits. `Y_S` is the scene luminance, which BT.2100 writes with BT.2020's
    coefficients over BT.2020 RGB; for BT.709 or Display P3 primaries it is taken with those
    primaries' own coefficients, the same luminance as the colour's BT.2020 RGB would give, and the
    scaled colour then converts to sRGB's primaries. The curves are written from the standards, not
    taken from `moxcms`'s tables.
  - A reduced decode of a 16-bit source filters its 16-bit codes, so a PQ or HLG curve keeps its
    depth through the reduction.
  - The result is encoded into extended sRGB as `Rgba16Float`, negative channels kept, and its
    size is checked against `MAX_DECODED_IMAGE_BYTES` before the copy is allocated.
  - Another `cICP` (an SDR transfer with wide primaries) converts as a profile does under ADR-0470
    §3. A narrow-range or non-RGB `cICP` is refused, logged as `image_profile_refused`, and the
    profile, if any, decides.
- **JPEG** decodes its base through `image` as before; its headers and its gain map are read with
  `zune-jpeg`.
  - The map is the second image of the Multi-Picture Format index; every count and offset is
    checked before it is followed, and the entry must lie inside the file.
  - Its ISO 21496-1 payload, else its XMP `hdrgm` attributes, gives the metadata. Each payload is
    one segment's body, so a JPEG's 16-bit segment length bounds it under 64 KiB.
  - An XMP field the packet states in a form or with a value that does not read refuses the map;
    only a field left out takes its default.
  - A value out of range, a map in the alternate's colour space, an Ultra HDR base marked as the
    HDR rendition, a map larger than its base, a map whose bytes with the base's pass
    `MAX_DECODED_IMAGE_BYTES` (checked before the map's decode), or a failed or panicking decode of
    the map (under `flui_foundation::panic::catch`) keeps the base as `Sdr` and logs
    `image_gain_map_refused` at `warn`.
  - `decode_at` scales the map by the base's factor.
- **KTX2** carries no range: an image that holds a `KTX 2.0` container's blocks (ADR-0474) has
  no decoded pixels for a gain to act on per texel before filtering, so `Image::try_with_range`
  refuses it (`InvalidGainMap::NotPixels`) and its `range()` is `Sdr`. Its texture entry is
  charged its blocks, a ranged image's entry its pixels, map and parameters. AVIF, HEIF and JPEG
  XL wait on a decoder in the build, and `docs/gaps.md` names them.
- **Pixel access.** `Image::content()` gives the base's pixels; `range()` gives the rest. An
  image's identity covers both: `try_with_range` allocates the new image before it frees the old,
  so the two never share a `data_ptr`, and the display list's fingerprint reads the range, the
  map's samples and its metadata. An image cache charges an image `Image::held_bytes`: its base's
  and its map's bytes.

### §2. Sampling

- **One include.** Every shader that draws an `Image` passes what it read through
  `shaders/include/image_sample.wgsl`: the 2D texture draws, their image-filter and isolation
  variants and the image shader (`image_shown`), `scene3d/pbr.wgsl` (for `base_color_tex`, while
  metallic-roughness, normal and occlusion maps stay linear data, and an emissive map 8-bit sRGB) and `scene3d/projective_card.wgsl`
  (`image_sample`). Each hands it the premultiplied colour it interpolated. A slot of a
  fragment program applies no range ([gaps](../gaps.md#image-sampling-limits-adr-0457-leaves)). The
  shader's texture bind group carries the image's map at binding 3 and its range's parameters at
  binding 4, a 6x1 `Rgba32Float` texture: the 2D fragment stages already bind two uniform buffers,
  and the engine draws on a device that allows two per stage
  (`a_device_of_two_fragment_uniforms_draws_under_a_clip_mask`). A texture that is not an `Image` with a
  range binds the texture cache's SDR range, whose mode returns the texel. The YUV variant samples
  no `Image`; its own uniform carries the surface's primaries and PQ or HLG transfer function.
- **`h` is a frame uniform,** carried in the viewport uniform and handed from the vertex stage to
  the fragment stage as a flat varying, for the same limit. It is the value the blit's parameters
  carry: a window slot's configured `OutputEncoding::headroom`
  (`1` with no blit). The slot sets it on the painter before each frame
  (`FramePainter::sample_images_for`); a frame drawn outside a slot samples for `1`.
- **For `GainMapped`.**
  - Following ISO 21496-1, the weight is `W = clamp((log2 h − headroom_base) /
    (headroom_alternate − headroom_base), 0, 1)`, which serves either order of the two headrooms.
  - The map is applied per channel to the straight texel in linear light, with its gamma and
    offsets, and the result is re-encoded before the texel is premultiplied, filtered or blended,
    so opacity and colour filters act on the rendition.
  - At `W = 0` the base is returned and the map is not sampled.
  - The texture cache uploads the map (`R8Unorm` or `Rgba8Unorm`) beside its image's texture in
    the same entry, under the same key, and counts its bytes in the entry's size. An image with a
    range is never packed into the atlas. The entry's size, its map and range parameters
    included, is what the texture cache charges to ADR-0461's ledger, and the ledger's order
    evicts the entry whole, so no map is evicted apart from its base.
- **For `Hdr` at `h = 1`.** The texel takes ADR-0256 §5's curve with `h = 1`, a hue-preserving
  scale by its peak, so an SDR window does not clamp per channel. On a window with headroom the
  texel is returned as it is, and the blit maps it.
- **What does not depend on `h`.** The recording, the chunk IR (ADR-0304) and the recording
  cache hold neither `h` nor `W`.

### §3. Copies that hold `h`

A change of `h` happens at a reconfigure, which owes a full frame and drops the retained image, so
the next frame redraws it at the new `h` from the same recordings. ADR-0473's scene images and
ADR-0472's snapshots, once built, are dropped with it: a snapshot is of the retained image at the
`h` of its frame. Tracking the display's current headroom, rather than the maximum it reports at
configure, is ADR-0256 §5's question, and `docs/gaps.md` already names it.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A PQ ramp 0..1000 nits, by `cICP`, by a profile's `cicp` tag, and by `cICP` beside an sRGB profile | each texel `nits/203` within 0.5% | `a_pq_image_decodes_relative_to_203_nits` |
| An HLG ramp | the inverse OETF and the OOTF at 1000 nits over 203, within 0.5% | `an_hlg_image_applies_its_ootf` |
| A P3 `cICP` PNG; a narrow-range `cICP`; a PQ PNG past the budget | wide `Rgba16Float`; refused once, sRGB; `TooLarge` with the float copy's bytes | `a_cicp_tagged_png_converts_at_decode` |
| A profile inflating to 8 MiB | refused, sRGB, no allocation above 2 MiB and 64 KiB | `a_refused_profile_decodes_as_srgb` |
| An HDR texel at twice SDR white sampled at `h = 1`, as an image and through an image shader | no channel above `1.0`, hue within 1° of the source | `an_hdr_image_keeps_its_hue_on_an_sdr_window` |
| One Ultra HDR JPEG and one ISO 21496-1 JPEG with a one-channel map, at `h` 1, 2 and their alternate headroom, as an image and through an image shader | base within 1/255; the rendition at `W` within 1% of the metadata's formula | `a_gain_map_is_weighted_by_the_headroom` |
| A gain-mapped image at 50% opacity over black | half the opaque result within 1% | `a_translucent_gain_mapped_image_blends_scene_referred` |
| ISO one-channel, ISO per-colour and Ultra HDR per-colour JPEGs, whole and reduced | map and metadata kept, the base equal to a plain decode | `a_gain_mapped_jpeg_keeps_its_map_and_metadata` |
| An MPF offset past the end, a map larger than its base, a gamma of 0, a map in the alternate's space, an HDR Ultra HDR base | base alone, `Sdr`, logged once | `a_refused_gain_map_keeps_its_base` |
| A panic in the map's decode; a map one byte past the budget | base alone; refused before the decode runs | `a_refused_gain_map_keeps_its_base_when_its_decode_panics`, `a_gain_map_past_the_budget_is_refused_before_its_decode` |
| A recording drawn at `h` 2, then 4, and a kept 3D scene across a headroom change or `release`/`restore` | one recording, replayed in the full frame the reconfigure owes, sampled for the new `h`, with kept 3D scene images dropped and retired | `a_change_of_headroom_drops_the_slots_copies`, `a_change_of_headroom_drops_kept_scene3d_images`, `release_and_restore_with_new_headroom_drops_kept_scene3d_images` |
| PQ and HLG in BT.709, Display P3 and BT.2020 primaries | each channel of the BT.2100 conversion within 0.5% | `pq_and_hlg_convert_from_each_primaries` |
| A per-channel map with asymmetric gains, gammas and offsets, its headrooms in both orders, at `h` 1, 2 and 16, drawn bilinear, nearest, minified through the taps and the sampler, through a rotated image shader, under a rounded clip, in a translucent layer and under `Screen` | each channel within 1% of the metadata's formula | `a_per_channel_gain_map_reads_alike_on_every_sampling_path` |
| A gain map over an HDR base; one painter at `h` 2, 4, 1, 2, 4; a device with two uniform buffers a fragment stage | the base's linear light gained; each frame at its own `h`; drawn | `a_gain_map_over_an_hdr_base_gains_its_linear_light`, `one_painter_samples_each_frame_for_its_own_headroom`, `a_ranged_image_draws_on_a_device_with_two_fragment_uniforms` |
| Metadata outside its ranges, an empty or short map, a map larger than its base, a `KTX 2.0` image with a range | `InvalidGainMap` naming the field; `NotPixels` | `a_gain_map_outside_its_ranges_is_refused`, `an_image_with_a_range_is_a_new_image_of_pixels` |
| An SDR image and the same pixels HDR or gain-mapped, maps that differ in one sample or one metadata field | distinct fingerprints | `a_fingerprint_reads_what_the_commands_draw` |
| A gain-mapped or HDR image on a 3D PBR material and on a projective card (`CardScene3d`), opaque and WBOIT translucent | base colour weighted by `h` or hue-scaled at `h = 1` within 2%; normal and metallic-roughness maps left as linear data | `scene3d_materials_and_projective_cards_weight_gain_maps_and_scale_hdr` |
| A gain-mapped image in the image cache and in the texture cache | charged its base and its map, and the range's parameters on the GPU | `a_gain_mapped_image_is_charged_its_map`, `an_image_range_is_charged_to_its_texture_entry` |

`gain_mapped_vs_plain_image_sampling_gpu_time_at_1080p` measures the GPU pass cost of a
gain-mapped sample against a plain one at 1920x1080 `Rgba16Float` (`h = 4`, NVIDIA GeForce RTX
3070 Ti DX12 medians over 25 frames: 2D 1-tap plain 560.13 us vs 1ch/3ch gain-map 844.80 us,
+284.67 us; 2D 4-tap bilinear plain 681.98 us vs 1ch 1673.22 us / 3ch 1675.26 us, +991.23 /
+993.28 us; `CardScene3d` pass plain 47.10 us vs 3ch gain-map 67.58 us, +20.48 us).

### Consequences

- Good, because PQ, HLG and gain-map photos show on SDR and HDR windows, and every blend and filter
  keeps the working target's one meaning.
- Good, because one texture set serves every window.
- Bad, because a gain-mapped sample costs a second fetch and per-channel arithmetic, and a ranged
  image is not batched through the atlas.
- Bad, because the blit's curve, not the image's mastering peak, decides how highlights compress
  on an HDR window, and the gain map's rendition above `1.0` is compressed by it like any other
  value.
- Bad, because PNG gains a direct decode path beside `image`'s.

### Confirmation

The targets' tests, and the parity rows for an HDR display (Windows), an EDR display (macOS) and an
Ultra HDR capable Android device, none run yet.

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
