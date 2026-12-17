# ADR-0470: A window paints wide only while a wide source is shown, and colours and images carry their space

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Supersedes on acceptance:** [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md)
  §3 in its choice of the working target, and §2 in the `WideGamut` pair and the display it
  treats as wide. ADR-0256's request, fallback, blit and tone mapping stay.

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| Any granted configuration other than `Srgb8` paints every frame into a retained `Rgba16Float` target and reaches the surface through the presentation blit | `crates/flui-engine/src/surface/color.rs:213-225`, `surface/slot.rs:66-68`, ADR-0256 §3 |
| A paint's colour is `Color`, sRGB-encoded and clamped to `0.0..=1.0`; `Color::from_display_p3` clamps a P3 colour into sRGB | `crates/flui-painting/src/styling/color.rs:12-25,1450-1460`, `paint/style.rs:139` |
| `LinearRgba` holds an extended-range colour (`LinearRgba::from_display_p3` keeps out-of-sRGB components), and only a readback test uses it | `styling/color.rs:1316-1400`, `crates/flui-engine/src/tests/hdr_readback.rs` |
| A decoded image becomes `into_rgba8()`: an embedded ICC profile or CICP tag is dropped, and the image is read as sRGB | `crates/flui-painting/src/paint/image_decode.rs:81,126-129` |
| `WideGamut` takes an 8-bit `DisplayP3` surface only, and sRGB content is re-encoded into 8-bit P3 codes with no dither | ADR-0256 §2 |
| A display that reports nothing (X11) is treated as wide | `surface/color.rs:209-210` |
| The PQ white is a constant 203 nits | `surface/color.rs:21` |
| No gradient or blit dithers | no `dither` in `crates/flui-engine/src` |

So an application that asks for `WideGamut` or `Hdr` doubles the memory of each window's targets
and adds a full-screen pass to every frame, and no source it can draw is wider than sRGB: a colour
cannot be wide, and an image's profile is discarded. An image tagged Display P3 is shown with
its codes read as sRGB, which desaturates it on every display.

The question: when does a window paint wide, and how does a source say it is wide?

## Decision drivers

- **An sRGB-only frame costs what `Srgb8` costs,** whatever the window requested.
- **A wide source is shown wide** where the display can, and correctly mapped where it cannot.
- **One working space,** ADR-0256 §3's extended-range sRGB encoding, so blending and every
  existing oracle stay as they are.
- **The space is known at the source,** converted once, not carried through every draw.
- **No new dependency:** `moxcms` 0.8 is already compiled into the workspace through `image`
  0.25.10 (`Cargo.lock`).

## Considered options

1. Keep ADR-0256 §3: every non-`Srgb8` grant paints wide every frame.
2. Paint wide while a wide source is in the frame, with colours and images that carry their
   space, converted at the source.
3. An application flag picks a 10-bit extended-sRGB target and keeps it (Flutter on iOS:
   `FlutterView.mm` sets `MTLPixelFormatBGRA10_XR` only when wide gamut is enabled and the
   display is not sRGB).
4. Wide only per layer: offscreen layers holding wide images use `Rgba16Float`, the rest 8-bit.

## Decision

Chosen option: 2. Android recommends the same switch for HDR images, made when the image is shown
and not for the whole activity (`developer.android.com/media/grow/ultra-hdr/display`); Skia and
SwiftUI convert a colour from its space when it is set (`SkPaint::setColor(SkColor4f,
SkColorSpace*)`, `Color(_:red:green:blue:opacity:)` with `RGBColorSpace`). Option 3 keeps the
cost when nothing is wide and stops at range 1.0 plus the XR margin. Option 4 cannot show a wide
colour drawn straight into the frame, and blends a wide layer into an 8-bit frame that clips it.

### §1. A frame reports its range, and the slot follows it

```rust
// crates/flui-painting/src/display_list/range.rs
/// The widest colour a recording holds, folded as draws are recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ContentRange {
    #[default]
    Srgb,
    /// A colour or image outside the sRGB gamut, within SDR white.
    Wide,
    /// A colour or image above SDR white.
    Extended,
}
```

A display list folds `ContentRange` as it records: a paint colour, a gradient stop, an image and an
external surface each contribute theirs, and a retained layer contributes the range of the list it
holds. The scene's range is the fold of its layers, computed with the scene and read by the slot.

The slot paints `Srgb8` (the 8-bit pair, straight into the swapchain) while the scene's range is
`Srgb`, whatever was requested. When a scene's range rises above `Srgb` and the request allows
it, the slot configures the surface with its granted wide pair and allocates the working target
before that frame records. It returns to `Srgb8` after 120 presented frames whose range is `Srgb`,
so a wide image scrolled across an edge does not reconfigure every frame. A switch damages the
whole frame. The request stays a ceiling: `Srgb8` never switches.

### §2. A colour carries its space

`Paint::color` becomes `PaintColor`:

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PaintColor {
    Srgb(Color),
    /// Extended-range linear sRGB, built from Display P3 or above-white values.
    Extended(LinearRgba),
}
```

`From<Color>` keeps every existing call site as it is. `PaintColor::display_p3(r, g, b, a)` builds
an `Extended` value through `LinearRgba::from_display_p3`. A gradient stop takes `PaintColor` too.
The value is converted to the working encoding once, at record, and its range is folded then.
`Color::from_display_p3` keeps its clamping meaning.

### §3. An image carries its space

Decoding reads the image's colour description: the CICP tag where the format has one, else the
ICC profile (`ImageDecoder::icc_profile`), else sRGB.

- An sRGB image decodes as today: RGBA8, no conversion.
- Any other description is converted by `moxcms` into the working encoding at decode. The result
  stays RGBA8 when every pixel lands inside `0.0..=1.0`; otherwise it is stored as `Rgba16Float`
  extended-range sRGB and reports `Wide` or `Extended`.
- A 16-bit PNG keeps its precision as `Rgba16Float`.
- A profile `moxcms` refuses decodes as sRGB and is counted once per image under
  `image_profiles_refused` on `flui.gpu`.

`Image` gains a pixel format, `Rgba8` or `Rgba16Float`, and its range. The texture cache uploads
either. HDR transfer images (PQ, HLG) and gain maps are not decided here: they need tone mapping at
draw against the display's headroom (Android's `Gainmap` formula, Skia's `SkGainmapShader`), and
T10 carries them as its own record.

### §4. Gradients and the 8-bit blit dither

A gradient drawn into an 8-bit target adds an 8x8 ordered dither of one code step (`1/255`) before
it is written, and the presentation blit dithers when it writes an 8-bit surface from the float
working target. A float target is not dithered. Impeller applies an 8x8 ordered dither in its
gradient shaders (`impeller/compiler/shader_lib/impeller/dithering.glsl`) at a fixed rate of
`1/64`; the amplitude here is the target's step, so an exact colour moves by at most one code.

### §5. The surface pair and the display

- `WideGamut` prefers `Rgb10a2Unorm` or `Rgba16Float` with `DisplayP3` where the surface lists one,
  then the 8-bit pair.
- A display that reports no colour description is sRGB: it gets no wide pair.
- The PQ white is the display's reported SDR white where it reports one, and 203 nits without.

### Consequences

- Good, because an application that asks for `Hdr` and shows only sRGB content pays nothing.
- Good, because a P3 photo and a P3 brand colour are shown as authored.
- Good, because gradients on 8-bit targets lose their steps.
- Bad, because the first frame that shows a wide source reconfigures the surface and allocates the
  working target: a cost measured by the perf scenario below.
- Bad, because `Paint::color` changes type: a reader that matched on `Color` matches on
  `PaintColor`.
- Bad, because a converted image may double its memory as `Rgba16Float`.

### Confirmation

- A readback test: a window requesting `Hdr` that draws only sRGB content renders into the
  swapchain with no working target (`Frame::report` counts no presentation blit), and switches
  when a `PaintColor::display_p3` fill appears.
- A test: after 120 `Srgb` frames the slot returns to `Srgb8`, and not after 119.
- A readback test: a PNG tagged Display P3 reads its red outside sRGB on a P3 target and as the
  gamut-mapped red on an sRGB target.
- A test: a profile `moxcms` refuses decodes as sRGB and counts once.
- A readback test: a gradient from `#202020` to `#242424` across 1024 pixels on an 8-bit target has
  no run of equal pixels longer than 64.
- A test of `resolve`: a display with no report gets no wide pair; `WideGamut` takes a 10-bit P3
  pair where listed.
- A perf scenario measures the switch frame on lavapipe against a steady frame.
- Parity rows for a P3 display (macOS) and an HDR display (Windows).

## Pros and cons of the options

### 1. Always wide when granted

- Good, because nothing changes.
- Bad, because the cost is paid for nothing, and no source is wide.

### 2. Wide while a wide source is shown

- Good, because cost follows content.
- Bad, because a switch frame costs a reconfiguration.

### 3. A fixed 10-bit target

- Good, because no switch.
- Bad, because it costs on every frame and holds little above white.

### 4. Wide per layer

- Good, because only wide layers pay.
- Bad, because a wide colour drawn into the frame is clipped.
