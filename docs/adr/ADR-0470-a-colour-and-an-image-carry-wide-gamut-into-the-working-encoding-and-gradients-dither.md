# ADR-0470: A colour and an image carry wide gamut into the working encoding, and gradients dither

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-16
- **Supersedes:** [ADR-0194](ADR-0194-continuous-color-and-opacity.md) for the Decision only in
  the range of the colour channels; [ADR-0149](ADR-0149-interpolation-contracts.md) for item 2
  only in its clause "Out-of-gamut results clamp per channel";
  [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md) for §2 only in
  the pair `WideGamut` takes, and for §4 only in the PQ white. ADR-0256's request, working space,
  blit and tone mapping stay.
- **Superseded-by:** [ADR-0525](ADR-0525-a-gradients-colours-are-even-points-a-pixel-mixes-two-of.md) for §4
  only in the pattern and the amplitude of the dither
- **Related:** [ADR-0444](ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md)
  (external surfaces keep their own conversion),
  [ADR-0457](ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md)
  (the image an oversized decode tiles),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger a texture is charged to),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the image batches)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| `Color` is a finite sRGB-encoded colour clamped to `0.0..=1.0`, and `Color::from_display_p3` clamps a P3 colour into sRGB | `crates/flui-painting/src/styling/color.rs:12-25,80,1450-1460` |
| A granted `WideGamut` or `Hdr` window paints into an extended-range `Rgba16Float` working target (ADR-0256 §3), where `Plus` sums above `1.0` and the 3D scene's extended output survive | `crates/flui-engine/src/surface/color.rs:213-225`; `rgba16f_plus_blend_under_antialias_clip_preserves_hdr_sum_above_one` |
| A decoded image becomes `into_rgba8()`, its ICC profile is not read, and a P3 photo shows its stored values as sRGB | `crates/flui-painting/src/paint/image_decode.rs:81,126-129`; `docs/gaps.md`, "Images decode on the UI thread without background lanes" |
| `image` 0.25.10 reads an ICC profile (`ImageDecoder::icc_profile`) but exposes no CICP tag, and the workspace builds it with `png`, `jpeg` and `gif` only | `image-0.25.10/src/io/decoder.rs`, `Cargo.toml:441` |
| `moxcms` 0.8.1 is in `Cargo.lock` as a dependency of `image` | `Cargo.lock` |
| `WideGamut` takes an 8-bit `DisplayP3` surface only | ADR-0256 §2 |
| No gradient dithers | no `dither` in `crates/flui-engine/src` |
| The PQ white is a constant 203 nits | `surface/color.rs:21` |

So a window that asks for wide colour can show wide highlights from blending and 3D, but no colour
or image an application supplies is wider than sRGB, and a tagged image is shown wrong on every
display.

The question: how does an application's colour or image reach the working encoding wide, and what
does a narrow target do with it?

## Decision drivers

- **A wide colour or image keeps its gamut** in a wide working target.
- **The same value draws on a narrow target** by one stated rule.
- **No second colour type** beside `Color` for what one type can hold.
- **A conversion runs once,** at construction or at decode, never per draw.
- **Bounded input:** a profile and a converted image have size limits.
- **No new crate in the build graph.**

## Considered options

1. Keep sRGB-only sources.
2. `Color` holds extended-range sRGB encoding; wide constructors build it; an image converts its
   profile into the same encoding at decode.
3. A second paint colour type (`PaintColor { Srgb, Extended }`) for wide values.
4. Images keep their source space and convert at sampling (Skia's colour-managed sampling).
5. The window paints wide only while a wide source is in the frame.

## Decision

Chosen option: 2. Skia and SwiftUI keep one colour type in extended-range sRGB and convert a wide
input when it is set (`SkPaint::setColor(SkColor4f, SkColorSpace*)`,
`include/core/SkPaint.h` on Skia `main`; `Color(_:red:green:blue:opacity:)` with `RGBColorSpace`,
Apple's SwiftUI documentation): one type covers paints, gradient stops, colour filters, shadows
and text alike. Option 3 splits every reader of `Paint::color` (71 files at `origin/main`) for a
case `Color` can hold. Option 4 splits ADR-0430's image batches by colour space and adds a
transform to each image draw. Option 5 was proposed first and withdrawn: the switch needs an owner
across the slot's configure paths, a release when the window goes idle, and the producer's own
mode on Android (`Window.setColorMode`), and it drops the `Plus` and 3D highlights an `Hdr` window
shows today. The cost of a wide window stays the cost an application asks for, as ADR-0256 states.

### §1. `Color` holds extended range

`Color`'s channels are finite sRGB-encoded values, no longer clamped to `0.0..=1.0`. The
constructors from bytes, hex and HSL keep producing values in range. New constructors build wide
values:

```rust
impl Color {
    /// A Display P3 colour (sRGB transfer, D65), kept outside sRGB as extended-range values.
    pub fn display_p3(r: f32, g: f32, b: f32, a: f32) -> Color;
    /// Whether any channel lies outside `0.0..=1.0`.
    pub fn is_extended(&self) -> bool;
}
```

`Color::from_display_p3`, whose clamping is the old form, is removed with its callers moved to
`display_p3`. Alpha stays in `0.0..=1.0`. A conversion defined only in range (`to_rgba8`, HSL,
HSV) clips each channel first; Oklab takes the extended value. A mix (`Color::lerp`, a tween)
clips each channel to `0.0..=1.0` joined with the range its endpoints span, and a colour converted
back from premultiplied Oklab (a spring) keeps a channel outside `0.0..=1.0`, landing one within
half a code step of it in the range. Equality and hashing stay lawful,
since channels stay finite and negative zero is still excluded. `LinearRgba` stays the linear form.

### §2. A narrow target clips

A colour or image drawn into an 8-bit target is clipped per channel when it is written, as a UNORM
target does. Gamut mapping by chroma reduction (CSS Color 4's OKLCH method) is not done: it would
run per pixel, or at record for a target the recording does not know.

### §3. An image converts its profile at decode

A decode reads the image's ICC profile (a PNG's `iCCP` inflated by FLUI within 1 MiB, a JPEG's
APP2 profile through `ImageDecoder::icc_profile`); a PNG's `cICP` and a profile's `cicp` tag come
first, and PQ or HLG decodes under ADR-0477 §1:
- no profile, or an sRGB profile: the image decodes as today, RGBA8, no conversion;
- another profile: `moxcms`, made a direct dependency of `flui-painting` at the version already in
  `Cargo.lock`, converts the pixels into extended-range sRGB encoding. The image stays RGBA8 when
  every channel lands within half a code step (`1/510`) of `0.0..=1.0`, clipped there; otherwise it
  is stored as `Rgba16Float`;
- a grey profile converts the image's grey, which `moxcms` reads only as grey channels;
- a profile over 1 MiB, or one `moxcms` refuses, decodes as sRGB and logs `image_profile_refused`
  at `warn` on `flui.painting` at the decode that met it.

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImagePixels {
    Rgba8,
    Rgba16Float,
}
```

`Image::pixels()` answers it. A 16-bit PNG with an sRGB profile or none decodes to RGBA8, as
today. `MAX_DECODED_IMAGE_BYTES` bounds the decoded output at its stored depth, so an
`Rgba16Float` image is refused at half the pixels. The texture cache uploads either format and
charges its bytes to ADR-0461's ledger. PNG decodes through `png` and reads `cICP`, and PQ, HLG
and gain-map images follow ADR-0477; another CICP value is converted by `moxcms` like a
profile.

### §4. Gradients dither

A gradient adds an 8x8 ordered dither of amplitude `±0.5/255` in the encoded space before its
colour is written, as Impeller's gradient shaders do (`impeller/compiler/shader_lib/impeller/dithering.glsl`,
which uses a fixed `1/64`). The dither is sign-preserving and not clamped, so an extended stop
keeps its range (Flutter clamped and lost wide gradients, flutter#157731). It does not depend on
the target's format, so a kept recording holds no format-dependent value; on a float target the
noise is below one 8-bit step. Nothing else dithers.

### §5. `WideGamut` prefers a deeper pair, and PQ white follows the display

- `WideGamut` takes `Rgb10a2Unorm` or `Rgba16Float` with `DisplayP3` where the surface lists one,
  then the 8-bit pair.
- The PQ white is the display's reported SDR white where it reports one, and 203 nits without.

### Consequences

- Good, because a P3 brand colour, a P3 photo and every colour-bearing type are shown wide in a
  wide window, with no new type.
- Good, because gradients lose their steps on 8-bit targets.
- Bad, because a reader of `Color`'s channels can meet values outside `0.0..=1.0`; each reader
  that assumes range is audited in the code change.
- Bad, because a wide image costs twice the memory as `Rgba16Float`.
- Bad, because a narrow target clips instead of mapping.

### Confirmation

- `display_p3_red_keeps_its_gamut_in_a_wide_target`: a `Color::display_p3(1, 0, 0, 1)` fill reads
  outside sRGB on an `Rgba16Float` working target and as `(1, 0, 0)` on an 8-bit one.
- `an_icc_tagged_png_converts_at_decode`: a PNG with a Display P3 profile decodes as
  `Rgba16Float` with its red outside sRGB; one whose pixels lie inside sRGB decodes as `Rgba8`;
  a 16-bit P3 PNG keeps a value no RGBA8 copy holds; a 16-bit sRGB or untagged PNG decodes as
  `Rgba8`. `a_reduced_icc_tagged_png_converts_at_its_size` and
  `a_grey_profile_converts_at_decode` hold a reduced decode and a grey profile.
- `a_wide_image_keeps_its_range_on_a_float_target` and
  `a_wide_image_with_a_mip_chain_keeps_its_range`: an `Rgba16Float` image keeps its channels on a
  float target, at level zero and through its mip chain.
- `a_spring_keeps_a_display_p3_colour_wide`: a spring between two P3 colours runs outside sRGB.
- `a_refused_profile_decodes_as_srgb`: an over-sized or malformed profile decodes as sRGB and logs
  once.
- `a_dithered_ramp_tracks_the_exact_ramp`: a gradient from `#202020` to `#242424` across 1024
  pixels on an 8-bit target: the mean of each 8x8 cell is within `0.225` of a code step of the exact
  ramp (undithered, the error reaches `0.5`); an extended stop survives on a float target.
- `wide_gamut_prefers_a_deeper_p3_pair`: `resolve` takes a 10-bit or FP16 P3 pair where listed;
  `pq_white_follows_the_display` and `the_presentation_blit_places_pq_white_at_the_display_white`:
  the PQ white is the display's, through the blit, and a reported white that is not finite and
  positive reads as 203 nits.
- `color_extended_range_is_finite_and_hashable`: the `Color` laws hold for extended values.
- `rg "Color::from_display_p3" crates packages` finds nothing.
- Parity rows for a P3 display (macOS) and an HDR display (Windows).

## Pros and cons of the options

### 1. sRGB-only sources

- Good, because nothing changes.
- Bad, because a wide window shows no wide source, and a tagged image is wrong everywhere.

### 2. Extended `Color`, images converted at decode

- Good, because one type covers every colour, and conversion runs once.
- Bad, because readers that assumed range must clip.

### 3. A second paint colour type

- Good, because `Color`'s range stays.
- Bad, because 71 files move, and colour filters, shadows and text stay narrow.

### 4. Convert at sampling

- Good, because a P3 image stays 8-bit.
- Bad, because image batches split by space, and each draw adds a transform.

### 5. Wide only while a wide source is shown

- Good, because an sRGB-only frame costs what `Srgb8` costs.
- Bad, because the switch needs an owner, an idle release and the platform's own mode, and drops
  today's `Plus` and 3D highlights.

## More information

Sources, read 2026-12-16: Skia `include/core/SkPaint.h` and `include/codec/SkCodec.h` on `main`;
Flutter `engine/src/flutter/shell/platform/darwin/ios/framework/Source/FlutterView.mm` and
`lib/ui/painting.dart` on `stable`; Impeller `dithering.glsl`; Android `Window.setColorMode` and
`Gainmap` reference pages; flutter/flutter#157731.
