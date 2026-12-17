# ADR-0469: A window's frame clears to the window's background, and a material window clears to transparent

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0256](ADR-0256-surface-colour-is-requested-and-converted-at-presentation.md)
  (the surface's configuration per window),
  [ADR-0341](ADR-0341-an-admitted-command-is-bound-to-a-publication-of-the-windows-capabilities.md)
  (`WindowCommand::SetMaterial` against the window's capabilities),
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §3 (a rect pass's first draw is the "opaque background" of `damage::begin_partial`),
  [ADR-0462](ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md)
  (the other setting that configures a held surface),
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
  (the retained image a partial clear writes)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| A window's full clear, an offscreen slot and a headless render clear to one constant, `BACKGROUND = Color::WHITE` | `crates/flui-engine/src/frame/protocol.rs:26-32`, `gpu_context.rs:512`, `headless.rs:1054`, `surface/present.rs:374` |
| A partial frame repaints its damage rect with that colour as an opaque `SrcOver` fill, which overwrites only because the colour is opaque | `crates/flui-engine/src/frame/damage.rs:160-192` |
| The present blits clear the swapchain image to opaque black before they draw, for the pixels outside the intermediate's viewport after a resize race | `crates/flui-engine/src/blit/copy.rs:300-318`, `blit/transform.rs:176-186` |
| Every window's surface is configured `CompositeAlphaMode::Auto` | `crates/flui-engine/src/surface/slot.rs:763` |
| On DX12 a configure of a held surface resizes its buffers and keeps the alpha mode the swapchain was created with | wgpu-hal 31.0.1 `src/dx12/mod.rs:1153-1186` |
| `WindowMaterial::System` is documented to show "wherever its content is transparent" | `crates/flui-platform/src/window/options.rs:508-532` |
| A Win32 window on build 22621 or later opens on Mica without a `SetMaterial`, and the extensions set Acrylic, Mica Alt and the AppKit materials without one | `crates/flui-native/src/window/windows/window.rs:857-883`, `apple/macos/backdrop.rs:29-70`, `docs/gaps.md` |
| The material is not a fact of the window's published state | `crates/flui-platform/src/window/state.rs:352-360`, `windows/window.rs:1649-1658` |

So the default Windows window, and any window with a material, paints white over the material
everywhere its content leaves transparent. An application cannot choose the colour under its
content either.

The question: what does a window's frame clear to, who decides, and how does it reach every clear?

## Decision drivers

- **The material shows where content is transparent,** however the material was applied: at open,
  by `SetMaterial`, or by a platform extension.
- **One value per frame, read by every clear** of that frame: full, partial, offscreen, headless,
  and the present blits.
- **A change reaches the screen** on the next frame, with or without other input, and survives a
  slot attached again.
- **A partial frame repaints its damage exactly,** whatever the background's alpha, on every
  device.
- **The surface's alpha mode does not change over a surface's life,** because DX12 cannot change
  it on a held swapchain.
- **No theme in the engine.**

## Considered options

1. Keep white.
2. A background set on the window's slot by a `RasterBackend` setter.
3. The background as part of each published scene, derived by the UI runtime from the window's
   colour and its published backdrop.
4. Always clear to transparent and let the application's root paint its own background.
5. The engine reads the background from the application's theme.

## Decision

Chosen option: 3. A value in each published scene orders with the frame that uses it, asks for a
frame when it changes, is carried by every frame after a slot is attached again, and is compared
by the scene differ like any other input. A slot setter (option 2) needs its own ordering with the
inbox, its own frame request, and its own copy across a re-attach, each a place to miss.
Option 4 shows opaque black under any pixel the root leaves unpainted, on the first frame and when
a resize exposes pixels before the root lays out; Compose and Flutter accept that, and a material
window would still need the transparent clear this record decides. Option 5 makes the engine read
widget state; a theme instead calls the window's setter (§1).

### §1. The value and where it comes from

```rust
// crates/flui-layer/src/scene/background.rs
/// What a frame clears to before content.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum SceneBackground {
    /// An opaque colour.
    Opaque(OpaqueColor),
    /// Transparent, so the window's backdrop shows; `fallback` where the surface cannot show it.
    Transparent { fallback: OpaqueColor },
}
```

`OpaqueColor` is a new type in `flui_painting::styling`: a `Color` whose alpha is 1, built by
`OpaqueColor::try_new(Color)`, so an opaque background cannot hold a translucent colour.
`SceneVersion` carries a `SceneBackground`, `Opaque(WHITE)` by default.

The UI runtime derives the value for each window from two facts:
- **The window's colour,** an `OpaqueColor` the application sets with
  `WindowHandle::set_background` (`flui-view`). It is held in the handle's shared record beside
  its `WindowControl`, not submitted as a `WindowCommand`, so the colour never crosses into
  `flui-platform`, whose `WindowControl` (`crates/flui-platform/src/window/state.rs:1116`) names
  no painting type. The record's owner, `WindowSource`, answers it to the UI runtime and tells the
  runtime when it changes, so every runner that builds a `WindowSource`, the headless one
  included, carries it with no code of its own. `AppConfig::background` sets it at open, white by
  default. A theme sets it the same way: `MaterialApp` and `CupertinoApp` call it with their
  scaffold background.
- **Whether the window has a backdrop,** a new `WindowState::backdrop: bool` the host publishes.
  Each host sets it whenever a backdrop is in place, by any path: at open (Win32 on Mica), on an
  applied `SetMaterial`, on a platform extension, and clears it when the backdrop goes. A refused
  `SetMaterial` leaves it unchanged.

The value is `Transparent { fallback: colour }` while `backdrop` is true, else `Opaque(colour)`.
A change of either fact publishes a new scene, which requests a frame, and the scene differ
damages the whole frame when the background changes, since the retained image holds the old one.

### §2. Every clear reads the frame's value

`frame::protocol::BACKGROUND` and `background_clear_value` go. The full clear, the offscreen and
headless clears and the present blits' clear use the frame's clear colour: the background's
colour, or `(0, 0, 0, 0)` when it is `Transparent` and the slot shows it (§3). A headless or
offscreen render with no scene background keeps white, so existing oracles keep their pixels.

A partial frame's damage clear is a draw in a pipeline of its own: blending off, one quad that
reaches a pixel past the scissor on every side, so every scissored pixel is written with full
coverage. It needs no coverage blend and no dual-source blending, and writes the retained image in
place as ADR-0464 has it. It replaces the opaque `SrcOver` fill of `damage::begin_partial`, which
is ADR-0454 §3's "opaque background".

### §3. The alpha mode is chosen once, at attach

The slot chooses the surface's alpha mode when it attaches the surface, and keeps it until the
surface is released:
- `PreMultiplied` when the window's capabilities report a material (`capabilities.material()`
  other than `NOT_ON_THIS_PLATFORM`) and the surface lists `PreMultiplied`;
- else `Opaque` when the surface lists it;
- else `Auto`, as today.

`Inherit` and `PostMultiplied` are never chosen: the engine writes premultiplied alpha, and
`Inherit` leaves the meaning of alpha to the window system.

A `Transparent` background on a slot whose mode is not `PreMultiplied` clears to its `fallback`,
so the window shows its colour and not black. The slot logs `background_downgraded` at `warn` on
`flui.gpu` once per attached surface, keyed by its `SurfaceGeneration`.

### Consequences

- Good, because a material window shows its material by every path that applies one, and an
  application chooses the colour under its content.
- Good, because the background orders with its frame and survives a re-attach with no extra state.
- Good, because the alpha mode never changes on a held surface.
- Bad, because a window that may carry a material presents a premultiplied swapchain even while
  opaque. The DX12 swapchain is a composition swapchain already (`surface/present.rs:308-330`);
  the compositor cost elsewhere is measured by the parity runs.
- Bad, because every host gains a `backdrop` fact to keep true.
- Bad, because a destination-reading draw (a backdrop filter, a blend mode) over a transparent
  background reads alpha 0, which is what lies behind it.
- The code change rewrites `crates/flui-engine/ARCHITECTURE.md`'s "Clears paint one constant" and
  `damage::begin_partial`'s note.

### Confirmation

- `transparent_background_clears_alpha_zero_on_full_and_partial_frames`: a readback reads alpha 0
  where nothing is drawn, on a full frame and on a partial frame whose damage held opaque content
  the frame before, with dual-source blending disabled on the device.
- `opaque_background_and_headless_default`: `Opaque(black)` reads black where nothing is drawn,
  and a headless render with no background still reads white.
- `alpha_mode_is_chosen_at_attach`: a surface listing `PreMultiplied` under a material capability
  configures it, one listing only `Opaque` configures `Opaque`, and one listing only `Inherit`
  configures `Auto`; a background change configures nothing.
- `downgraded_transparent_clears_to_fallback_once`: on an `Opaque` slot, `Transparent { fallback:
  black }` reads black, and the warning fires once per surface generation.
- `background_change_publishes_and_damages_whole_frame`: an idle window whose `backdrop` turns true
  presents a new full frame with no other input.
- A test of the headless host: `backdrop` turns true at an applied `SetMaterial(System)`, stays
  false after a refused one, and a headless window opened with a material reports it.
- `rg "frame::protocol::BACKGROUND|background_clear_value" crates` finds nothing.
- Parity rows for a material window on Windows 11 (the default Mica window included) and macOS.

## Pros and cons of the options

### 1. White

- Good, because nothing changes.
- Bad, because a material never shows behind content, and an application cannot choose the
  colour under it.

### 2. A slot setter

- Good, because the engine holds the value where it configures the surface.
- Bad, because the value needs its own frame request, its own ordering with the frames in the
  inbox, and its own copy across a re-attach.

### 3. In the published scene

- Good, because ordering, the frame request, re-attach and damage follow from the scene.
- Bad, because the scene carries one more field.

### 4. Always transparent

- Good, because the engine holds no colour.
- Bad, because unpainted pixels show black on an opaque surface, and a material window still
  needs a transparent clear.

### 5. From the theme

- Good, because the application states its colour once.
- Bad, because the engine reads widget state across the layers.
