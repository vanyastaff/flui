### Added

- **`flui-painting`**: `Color::display_p3` builds a Display P3 colour kept outside sRGB as
  extended-range values, and `Color::is_extended` tells such a colour apart
  ([ADR-0470](/docs/adr/ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md)).
- **`flui-painting`**: `Image::decode` converts an image's ICC profile into the working encoding
  through `moxcms`. An image whose colours leave sRGB is stored as `ImagePixels::Rgba16Float`
  (`Image::pixels`), and `Image::try_from_pixels` builds one from half floats. A profile over
  1 MiB, or one `moxcms` refuses, decodes as sRGB and logs `image_profile_refused`.
- **`flui-engine`**: gradients dither with an 8x8 ordered pattern of at most `±0.5/255`, so a
  slow ramp no longer bands on an 8-bit target; an extended stop keeps its range.

### Changed

- **`flui-painting`**: `Color` holds extended range in the sRGB encoding, its channels finite
  within `±65504`. `to_rgba8`, `to_argb`, HSL, HSV, `luminance` and the separable and
  non-separable blend modes read each channel clipped to `0.0..=1.0`; `blend_over`, `multiply`,
  `darken`, `lighten` and `lerp` keep the range. `srgb_to_linear` and `linear_to_srgb` mirror the
  transfer through zero, and `Color`'s serde wire accepts channels outside `0.0..=1.0`.
  `Color::to_display_p3` no longer clamps: a colour outside Display P3 gives components below
  zero or above one. `Color::from_premultiplied_oklab`, and so a spring over a colour, keeps a
  channel outside sRGB.
- **`flui-painting`**: `Image`'s serde form carries a `pixels` field (`Rgba8` or
  `Rgba16Float`); a form without it reads as RGBA8. `RadianceSh9::try_from_equirect` projects an
  `Rgba16Float` image from its half floats.
- **`flui-painting`**: an image with a grey ICC profile converts through it.
- **`flui-engine`**: an external texture's CPU frame that is `Rgba16Float` is refused with
  `ExternalTextureError::UnsupportedFormat`; a CPU frame is RGBA8.
- **`flui-painting`**: `MAX_DECODED_IMAGE_BYTES` bounds a decode at its stored depth, so an
  `Rgba16Float` image is refused at half the pixels of an RGBA8 one.
- **`flui-engine`**: a `WideGamut` window takes a 10-bit, then an FP16, Display P3 surface before
  an 8-bit one, and an HDR10 surface places SDR white at the display's reported white, 203 nits
  where it reports none.

### Removed

- **`flui-painting`**: `Color::from_display_p3`, which clipped a P3 colour into sRGB; use
  `Color::display_p3`.
