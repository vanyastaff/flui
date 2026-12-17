# ADR-0475: LCD text draws where the display reports a horizontal subpixel order, on an opaque resting target, through dual-source blending

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the grid route), [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  (the coverage correction),
  [ADR-0469](ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)
  (`SceneBackground`, opaque or transparent)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| The rasteriser hints for a horizontal LCD layout and produces a one-channel mask | `crates/flui-painting/src/glyphs/rasterizer.rs:20-23` |
| `DisplayDescription` has no subpixel order | `crates/flui-platform/src/display.rs:519-544` |
| A window's state names the display it is on | `crates/flui-platform/src/window/state.rs:426` |
| The engine requests `DUAL_SOURCE_BLENDING` where the adapter has it | `crates/flui-engine/src/headless.rs:81-97` |
| Win32 reports ClearType's orientation (`SPI_GETFONTSMOOTHINGORIENTATION`), Wayland an output's `subpixel` (`unknown`, `none`, `horizontal_rgb`, `horizontal_bgr`, `vertical_rgb`, `vertical_bgr`), and X11 RandR an output's RENDER `SubPixel` | `windows` 0.62 `Win32::UI::WindowsAndMessaging`; `wayland-client` 0.31 `wayland.xml`; `x11rb-protocol` 0.14 `render.rs` |

Small text on a low-density striped display reads sharper with per-subpixel coverage, which
Windows (ClearType), Chromium on Windows and Linux, and FreeType-based desktops draw. macOS
dropped subpixel antialiasing in 10.14, and phones and the web report no stripe order.

LCD coverage is wrong wherever the stripe order is unknown or the glyph does not land on the
display's pixels as drawn:
- on a transparent target, since three alphas do not compose into one;
- under rotation or sub-pixel motion;
- through an offscreen layer that is resampled or filtered;
- on a display whose order differs from the one rasterised.

The question: when does a glyph draw three coverages, where does the order come from, and how is
the result blended?

## Decision drivers

- **Never wrong fringes:** LCD only where every condition holds, grayscale otherwise.
- **The order comes from the host,** typed, with an absence that means grayscale.
- **One mask key per order,** and a recording that changes with the decision.
- **No read of the destination:** blending stays in fixed function.

## Considered options

1. No LCD text.
2. LCD where the host reports a horizontal order, the target is the window's opaque target, the
   run is on the resting grid at 48 px or less, and the device has dual-source blending; blended
   with a second source output per channel.
3. As 2, blending by reading the destination in the shader (framebuffer fetch).
4. As 2, against the known opaque background colour instead of the destination, as
   text drawn into an opaque layer of known colour can be.

## Decision

Chosen option: 2.
- **Option 3:** WebGPU has no framebuffer fetch.
- **Option 4:** it is wrong over any content but the background.
- **Option 1:** it gives up sharper small text on the displays that are still common on desktops.

The 48 px limit is Skia's `SK_MAX_SIZE_FOR_LCDTEXT` (`src/core/SkScalerContext.cpp` on `main`),
above which the stripes no longer read sharper.

### §1. The order, from the host

```rust
// crates/flui-platform/src/display.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SubpixelOrder {
    #[default]
    Unknown,
    None,
    HorizontalRgb,
    HorizontalBgr,
    VerticalRgb,
    VerticalBgr,
}
// DisplayDescription gains `pub subpixel: SubpixelOrder`.
```

Each host fills it:
- **Win32:** `HorizontalRgb` or `HorizontalBgr` when `SPI_GETFONTSMOOTHINGTYPE` is ClearType,
  from `SPI_GETFONTSMOOTHINGORIENTATION`, re-read on `WM_SETTINGCHANGE`; otherwise `None`.
- **Wayland:** from `wl_output.geometry`'s `subpixel`.
- **X11:** from RandR's output `subpixel_order`.
- **AppKit, UIKit, Android and the web:** `None`.
- **The headless host:** whatever its window spec names, `None` by default.

### §2. When a glyph draws LCD coverage

A glyph run draws LCD coverage only when all of these hold; otherwise it draws grayscale, as
today:
- its window's display reports `HorizontalRgb` or `HorizontalBgr`;
- the frame's background is `SceneBackground::Opaque` (ADR-0469);
- the run is drawn into the window's own target, not into an offscreen layer, a filter's input
  or a group with opacity;
- the run takes ADR-0430's `Grid` route, at a device size of 48 px or less;
- the device has `DUAL_SOURCE_BLENDING`.

A vertical order draws grayscale. Its masks would need a second subpixel axis and no host above
reports one in practice.

### §3. The mask and its blend

- **Rasterising.** An LCD glyph is rasterised at three times the horizontal resolution and
  filtered with FreeType's default five-tap filter (`FT_LCD_FILTER_DEFAULT`,
  `src/base/ftlcdfil.c`) into three coverages, swapped for BGR.
- **The atlas.** The result lives on an `Rgba8Unorm` atlas page of its own, keyed by
  `GlyphKey::lcd: Option<SubpixelOrder>`.
- **The shader.** The glyph shader applies ADR-0471's coverage table to each channel. It writes
  the colour to the first output and `colour.a × coverage.rgb` to the second, blended
  `Src1 × src + (1 − Src1) × dst` per channel.
- **The recording key.** It holds the decision's inputs: the order, the background's opacity and
  the dual-source capability. A window moved to a display with another order, or a material
  turned on, records its text again.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A 12 px run on an opaque `HorizontalRgb` window | three distinct channel coverages at its edges | `lcd_text_draws_per_channel_coverage` |
| The same run on BGR | channels swapped | `bgr_order_swaps_the_channels` |
| The run on a transparent background, in a layer, rotated, above 48 px, or without dual-source blending | equal to the grayscale run | `lcd_text_falls_back_to_grayscale_when_a_condition_fails` |

### Consequences

- Good, because small text is sharper on striped desktop displays.
- Bad, because a second atlas page and a second blend state, per pipeline that draws text.
- Bad, because a window crossing displays re-records its text.
- Neutral: macOS, iOS, Android and the web keep grayscale text.

### Confirmation

- `lcd_text_draws_per_channel_coverage` and `bgr_order_swaps_the_channels`: headless readback.
- `lcd_text_falls_back_to_grayscale_when_a_condition_fails`: one case per condition.
- `a_display_change_records_the_text_again`.
- `each_host_reports_its_subpixel_order`: the host's pure parts on Linux CI, and rows of
  `platform-parity.toml` for the native runs.

## Pros and cons of the options

### 1. No LCD

- Good, because one mask kind.
- Bad, because small text is softer on striped displays.

### 2. Conditions, dual-source blend

- Good, because it is right wherever it draws, and blending stays fixed function.
- Bad, because many conditions, each a fallback to test.

### 3. Framebuffer fetch

- Good, because no second output.
- Bad, because WebGPU has none.

### 4. Against the background colour

- Good, because no second output.
- Bad, because it is wrong over anything but the background.
