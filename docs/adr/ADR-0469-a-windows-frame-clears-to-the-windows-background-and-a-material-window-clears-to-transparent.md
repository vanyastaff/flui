# ADR-0469: A window's frame clears to the window's background, and a material window clears to transparent

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md)
  (the surface's configuration per window: the alpha mode joins it),
  [ADR-0341](ADR-0341-an-admitted-command-is-bound-to-a-publication-of-the-windows-capabilities.md)
  (`WindowCommand::SetMaterial` is admitted against the window's capabilities)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| Every frame clears to one constant, `BACKGROUND = Color::WHITE`: the full clear of a window, an offscreen slot and a headless render | `crates/flui-engine/src/frame/protocol.rs:26-32`, `gpu_context.rs:512`, `headless.rs:1054`, `surface/present.rs:374` |
| A partial frame repaints its damage rect with that colour as an opaque `SrcOver` fill, which overwrites only because the colour is opaque | `crates/flui-engine/src/frame/damage.rs:160-192` |
| Every window's surface is configured with `CompositeAlphaMode::Auto` | `crates/flui-engine/src/surface/slot.rs:763` |
| `WindowMaterial::System` is the window system's material, documented to show "wherever its content is transparent"; macOS puts an `NSVisualEffectView` behind FLUI's view and Windows sets `DWMSBT_MAINWINDOW` | `crates/flui-platform/src/window/options.rs:508-532`, `crates/flui-native/src/window/apple/macos/backdrop.rs:29-40`, `crates/flui-native/src/window/windows/backdrop.rs:204` |
| The engine learns per-window state through `RasterBackend` setters (`set_display_color`, `set_frame_latency`); nothing tells it the window's material | `crates/flui-engine/src/executor/backend.rs:57-64` |

So a window that asks for its system material paints white over it everywhere content leaves
transparent, and the material shows only in the frame. An application cannot choose the colour
under its content either.

The question: what does a window's frame clear to, and who says?

## Decision drivers

- **The material shows where content is transparent,** as `WindowMaterial` documents.
- **One owner of a window's background,** read by every clear: full, partial, offscreen, headless.
- **A partial frame repaints its damage exactly,** whatever the background's alpha.
- **The surface's alpha mode follows the background,** and a host that cannot composite alpha
  says so instead of showing black.
- **No theme in the engine:** the engine draws a colour it is given; it reads no widget state.

## Considered options

1. Keep white.
2. A per-window `WindowBackground` the application runtime sets on the window's slot, opaque by
   default and transparent under a material, read by every clear.
3. Always clear to transparent and let the application's root paint its own background.
4. The engine reads the background from the application's theme.

## Decision

Chosen option: 2. A background is window state, like the display colour and the frame latency the
slot already holds. Option 3 shows undefined or black pixels on an opaque surface wherever the
root does not paint, and on the first frame. Option 4 makes the engine read widget state.

### §1. The value and its owner

```rust
// crates/flui-engine/src/surface/background.rs
/// What a window's frame clears to before content.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum WindowBackground {
    /// An opaque colour; `Color::WHITE` by default.
    Opaque(OpaqueColor),
    /// Transparent: the window system's material, or the desktop, shows through.
    Transparent,
}
```

`OpaqueColor` (`flui_painting::styling`) is a `Color` whose alpha is 1, built by
`OpaqueColor::try_new`, so an opaque background cannot hold a translucent colour. The slot holds the
value. `RasterBackend` gains `set_background(slot, WindowBackground)`, beside `set_display_color`.
`frame::protocol::BACKGROUND` and `background_clear_value` go, and each clear reads the slot's
value. A headless or offscreen render takes it from its own configuration, `Opaque(WHITE)` by
default, so existing tests keep their pixels.

An application states its window's opaque colour with `WindowHandle::set_background(OpaqueColor)`
(`flui-view`), beside `WindowHandle::set_material` (`crates/flui-view/src/window_handle.rs:183`).
The application runner (`flui-app`) sets the slot's value:
- when it opens a window: `Opaque(WHITE)`;
- when the application sets a background, which no window system needs and so stays with the
  runner rather than becoming a `WindowCommand`, and when the window applies `SetMaterial`: under
  `System` the value is
  `Transparent`, under `Opaque` it is the window's opaque colour.

A change of background damages the whole frame, because the retained image holds the old one.

### §2. The partial clear replaces

A partial frame's damage clear draws the background with blending off, as a replace of a rect its
scissor covers fully, so a transparent background clears retained pixels instead of blending over
them. Coverage is 1 at every scissored pixel, as today, so the replace needs no dual-source blend.

### §3. The surface's alpha mode follows

An opaque background configures the surface `CompositeAlphaMode::Opaque`. A transparent one takes
`PreMultiplied` where the surface lists it, else `Inherit`, else stays `Opaque`. In the last case
the slot reports `background_downgraded` once at `warn` on `flui.gpu`, as ADR-0256 reports a colour
downgrade, and clears to the window's opaque colour. A change of background configures the held
surface again.

### Consequences

- Good, because a material window shows its material, and an application chooses the colour
  under its content.
- Good, because every clear reads one value, and the partial clear is exact for any alpha.
- Bad, because a background change repaints the whole window.
- Bad, because whether each host's compositor takes a transparent swapchain is unknown until it
  runs there; each is a parity row.

### Confirmation

- A readback test: a slot with `Transparent` reads alpha 0 wherever nothing is drawn, on a full
  frame and on a partial frame whose damage held opaque content the frame before.
- A readback test: a slot with `Opaque(black)` reads black where nothing is drawn, and a headless
  render with no background set still reads white.
- A test of the slot's configuration: `Transparent` on a surface whose capabilities list
  `PreMultiplied` configures it, and on one listing only `Opaque` configures `Opaque` and reports
  the downgrade once.
- A runtime test: `set_material(System)` on a headless window sets `Transparent` on its slot,
  `set_background(black)` under `Opaque` sets `Opaque(black)`, and
  `set_material(Opaque)` restores the opaque colour.
- `rg "frame::protocol::BACKGROUND|background_clear_value" crates` finds nothing.
- Parity rows for a material window on Windows 11 and macOS, run on those systems.

## Pros and cons of the options

### 1. White

- Good, because nothing changes.
- Bad, because a material never shows behind content, and an application cannot choose the
  colour under it.

### 2. A per-window background

- Good, because one owner serves every clear, and the engine reads no widget state.
- Bad, because the runtime must set it on each material change.

### 3. Always transparent

- Good, because the engine holds no colour.
- Bad, because an opaque surface shows undefined pixels where the root does not paint.

### 4. From the theme

- Good, because the application states its colour once.
- Bad, because the engine reads widget state across the layers.
