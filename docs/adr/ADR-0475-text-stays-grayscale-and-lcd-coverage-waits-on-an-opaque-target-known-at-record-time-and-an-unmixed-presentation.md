# ADR-0475: Text stays grayscale, and LCD coverage waits on an opaque target known at record time and an unmixed presentation

- **Status:** Superseded (2026-12-24)
- **Date:** 2026-12-17
- **Superseded-by:** [ADR-0526](ADR-0526-text-takes-the-stripes-of-its-display-where-its-place-is-opaque.md)
  in full: a mask holds the grayscale coverage and that of each stripe, and the frame, which knows the
  place under a glyph, picks one
- **Related:** [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the grid route),
  [ADR-0469](ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)
  (a material window clears to transparent),
  [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  (the coverage correction), [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md)
  (dual-source blending is an optimisation)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| The rasteriser hints for a horizontal LCD layout and produces a one-channel mask | `crates/flui-painting/src/glyphs/rasterizer.rs:22-25,646-650` |
| A Win32 window on build 22621 or later opens on Mica, so its frame background is transparent | ADR-0469, context and §1; `crates/flui-native/src/window/windows/backdrop.rs:198-235`, `window.rs:882-890` |
| A wide-gamut or HDR window's present blit multiplies each pixel by a primaries matrix and may apply PQ | `crates/flui-engine/src/surface/color.rs:458-520`, `blit/transform.rs` |
| A run's glyph keys and recording are chosen before the compositor decides whether the run lands in the window's target or in an offscreen layer, a filter input or an opacity group | ADR-0425 §3 (kept recordings), `crates/flui-engine/src/record/` |
| Dual-source blending is an optimisation, never a switch on the picture | ADR-0103; `crates/flui-engine/src/pipelines/variants.rs:380-405` |
| `DisplayDescription` has no subpixel order, and Chromium reads it from the user's font settings (`SPI_GETFONTSMOOTHING`, ClearType's per-monitor `PixelStructure`, GTK and fontconfig `rgba`), not from the output | `crates/flui-platform/src/display.rs:519-544`; Chromium `ui/gfx/font_render_params_win.cc`, `font_render_params_linux.cc` |

LCD coverage is right only where each subpixel's coverage reaches its own subpixel. That requires
all of these:
- an opaque destination, since three alphas do not compose into one;
- a target composited 1:1;
- no matrix mixing the channels on the way to the display;
- a stripe order the user and the panel agree on, turned by the output's rotation.

On `origin/main` the default Windows 11 window fails the first, every colour-managed window fails
the third, and the recording cannot know the second.

The question: does FLUI draw LCD text now, and if not, what must hold before it does?

## Decision drivers

- **Never wrong fringes.**
- **A rule the recording can know:** the coverage kind is part of a glyph key and a kept
  recording, so it cannot depend on where a later compositor places the run.
- **Dual-source blending stays an optimisation** (ADR-0103).

## Considered options

1. Grayscale everywhere, with the coverage correction of ADR-0471.
2. LCD where the display reports a horizontal order, the frame background is opaque, the run is
   in the window's target on the resting grid at 48 px or less, and the device has dual-source
   blending.
3. As 2, with the order taken from the user's font settings and rotated by the output transform,
   the output encoding required to be `Identity`, and the target decided at record time by
   marking a subtree that never enters a layer.

## Decision

Chosen option: 1.
- **Option 2 draws wrong fringes:**
  - on a rotated output;
  - against a user who turned smoothing off;
  - through a colour-managed present;
  - and from a kept recording replayed into a layer.

  It also never draws on the default Windows 11 window, which is on Mica.
- **Option 3 would be correct,** but it needs three things FLUI does not have: a record-time
  promise that a subtree is never composited, a per-channel coverage table, and a subpixel order
  with its rotation from every host. Its gain shrinks as displays reach two device pixels per
  logical pixel; macOS has drawn grayscale text by default since 10.14.

ADR-0471's correction is the whole of FLUI's text-weight work. The rasteriser keeps hinting for a
horizontal layout, which places stems for grayscale as for LCD, and its mask stays one channel.

### What reopens LCD

A later record may choose option 3 once all of these exist, each its own decision:
- a subtree property, set at record time, that the compositor honours by never placing the
  subtree in an offscreen layer, a filter input or an opacity group;
- `SubpixelOrder` on `DisplayDescription` from the user's settings (Win32 `SPI_GETFONTSMOOTHING`,
  ClearType's `PixelStructure` per monitor; GTK and fontconfig `rgba`), rotated by the output
  transform, with a typed absence;
- a portable blend for per-channel coverage where dual-source blending is absent;
- per-channel rows of ADR-0471's table.

### Consequences

- Good, because no fringes are ever wrong, and one mask kind.
- Bad, because small text on a striped low-density display is softer than in a ClearType
  application.
- Neutral, because no production code changes: only the confirmation test is added to hold the
  one-channel rule.

### Confirmation

- `glyph_masks_are_one_channel`: every mask the rasteriser produces for a non-colour glyph is one
  channel, which holds the decision until a record reopens it.
- This record is read before any change that adds a second coverage channel.

## Pros and cons of the options

### 1. Grayscale

- Good, because it is right everywhere, and the atlas keeps one mask kind.
- Bad, because ClearType's sharpness is absent on low-density displays.

### 2. LCD under host-reported conditions

- Good, because it is sharper where it holds.
- Bad, because it is wrong on rotated outputs, against user settings, through colour management
  and in layers, and it never applies to the default Windows 11 window.

### 3. LCD with record-time guarantees

- Good, because it would be right.
- Bad, because it needs three mechanisms FLUI lacks, for a gain that falls with display density.
