# ADR-0469: A window's frame clears to the window's background, and a material window clears to transparent

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-16
- **Revised:** 2026-12-29 (a window opens on a material only where it asks for one, and shows its colour wherever
  no frame reaches, on every host)
- **Superseded-by:** [ADR-0577](ADR-0577-a-native-view-lies-under-the-windows-surface-and-shows-through-a-hole-the-frame-cuts-for-it.md) §3 for §3 in
  part: a window that holds a native view takes `PreMultiplied` too, and the mode is chosen again as
  the first view comes and the last one goes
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

As this was decided, on 2026-12-16:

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

So the default Windows window of that day, and any window with a material, painted white over the
material everywhere its content left transparent, and an application could not choose the colour
under its content either.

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
  `flui-platform`, whose `WindowControl` names no painting type. The record's owner,
  `WindowSource`, answers it to the UI runtime (`WindowSource::scene_background`) and runs the
  runtime's hook (`WindowSource::on_background_change`) when it changes, so every runner that
  builds a `WindowSource`, the headless one included, carries it with no code of its own.
  `AppConfig::background` sets it at open through `PresentationWindow::with_background`, white by
  default; every runner builds its window through one function that applies it. A theme sets it
  the same way: `MaterialApp` with its colour scheme's surface and `CupertinoApp` with its resolved
  scaffold background hand it to `WindowBackground`, which sets it when it mounts and whenever the
  colour changes, and leaves the window's colour as it is when the theme's colour is translucent.
- **Whether the window has a backdrop,** `WindowState::backdrop: bool`, a fact of the snapshot the
  host publishes. Each host sets it whenever a backdrop is in place, by any path: at open
  (`WindowOptions::material`, `AppConfig::window_material`), on an applied `SetMaterial`, on a
  platform extension, and clears it when the backdrop goes. A refused `SetMaterial` leaves it
  unchanged. A recording writes it and a replay publishes it.

A window opens opaque unless it asks. A material is drawn from the desktop's wallpaper in the system's
theme, and an application that draws in colours of its own cannot know what its text will stand on:
black text on the Mica of a dark desktop is not legible. An opaque window also has the
stripes of the display for all its text
([ADR-0528](ADR-0528-text-takes-the-stripes-of-its-display-where-its-place-is-opaque.md)). On Windows
such a window leaves `DWMSBT_AUTO`, so its title bar is the one every window of the desktop has.

The value is `Transparent { fallback: colour }` while `backdrop` is true, else `Opaque(colour)`.
The hook runs after the record is committed: `set_background` replaces the colour before it
runs the hook, and `WindowSource::publish` only notes a changed backdrop, whose hook
`WindowSource::drain` runs, contained, before it delivers the snapshot to its subscribers. A hook
that panics leaves the colour, the snapshot and the next publication standing. The hook asks for
a frame; until a frame publishes the value, the presentation owes it
(`PresentationState::owes_background`), which every frame gate reads with the other versions a
frame that paints nothing still publishes (`owes_publication`). The scene differ damages the whole
frame when the background changes, since the retained image holds the old one.

A host that shows a part of the window no frame reaches gives it the same colour
(`HostWindow::set_uncovered_color`), which the composition root passes once for each new one. Before the
first the window has the host's own: the theme's, and on a phone the launch screen's.
- **iOS:** while a screen turns, the view's layer is animated from the old size and the layer the frames
  draw into already has the new one, and the `UIWindow` shows around the view. The colour is the one of
  the frame just shown.
- **Windows:** the window's own surface, which GDI draws, lies under its swap chain, and shows where that
  does not reach. In a window with a backdrop the surface is cleared, or it would hide the backdrop, and at
  once: a paint asked for later may lose its erasing. The system's frame reaches under all of the content of
  such a window only, since the backdrop is drawn in the frame alone; an opaque window with it would have a black
  title bar while it is active, and the bar's colour in the strip a resize uncovers. A window without the system's title bar has
  one line of the frame, for its shadow, so the colour is laid with its alpha: one without is added to what the frame shows.
- **Under a native view** that has painted nothing, on Windows, macOS and iOS
  ([ADR-0577](ADR-0577-a-native-view-lies-under-the-windows-surface-and-shows-through-a-hole-the-frame-cuts-for-it.md) §5),
  in a window on a material too.
- **The system bars of a phone** draw the icons that are seen on it, until the content asks for others
  ([ADR-0232](ADR-0232-annotated-regions-and-overlay-style.md)).

### §2. Every clear reads the frame's value

`frame::protocol::BACKGROUND` and `background_clear_value` go. The full clear, the offscreen and
headless clears and a window's present blit use the frame's clear colour
(`frame::clear::ClearColor`): the background's colour, or `(0, 0, 0, 0)` when it is `Transparent`
and the slot shows it (§3). A headless or offscreen render, and the test and bench blits, with no
scene's version keep `ClearColor::default`, white, so existing oracles keep their pixels.

A partial frame's damage clear is a draw in a pipeline of its own (`replay::background_clear`):
blending off, one triangle over the whole attachment under the damage rect's scissor, so every
scissored texel takes the clear colour, alpha included, with full coverage. It needs no coverage
blend and no dual-source blending, and writes the retained image in place as ADR-0464 has it. It
replaces the opaque `SrcOver` fill of `damage::begin_partial`, which was ADR-0454 §3's "opaque
background". The clears are drawn in the pass that seeds the four-sample target from a copy of the
destination (`GpuReplay::seed_msaa`), after the seed and before any item: the rects of a damage
region are disjoint, so their order does not matter. That pass resolves into the destination when
no item follows it, or when the first item does not open a pass that resolves before it reads the
destination (a backdrop, a blend that reads the destination, portable coverage,
`replay::first_pass_resolves_before_a_read`), so a destination read inside a cleared rect reads
the background and not the retained pixels.

### §3. The alpha mode is chosen once, at attach

The slot chooses the surface's alpha mode when it attaches the surface, and keeps it until the
surface is released:
- `PreMultiplied` when the window can draw a material now (`capabilities.material()` is
  available: a material absent on this platform, this device or this host shows none) and the
  surface lists `PreMultiplied`;
- else `Opaque` when the surface lists it;
- else `Auto`, as today.

`Inherit` and `PostMultiplied` are never chosen: the engine writes premultiplied alpha, and
`Inherit` leaves the meaning of alpha to the window system.

A `Transparent` background on a slot whose mode is not `PreMultiplied` clears to its `fallback`,
so the window shows its colour and not black. The slot logs `background_downgraded` at `warn` on
`flui.gpu` once per attached surface: releasing the surface resets it.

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
### Confirmation

- `transparent_background_clears_alpha_zero_on_full_and_partial_frames`: a readback reads alpha 0
  where nothing is drawn, on a full frame and on a partial frame whose damage held opaque content
  the frame before, with dual-source blending disabled on the device, and a pixel outside the
  damage keeps what the full frame drew.
- `a_mid_tone_background_clears_a_partial_frame_as_the_full_frame_does`: the partial clear writes
  the colour exactly, under its scissor.
- `a_destination_reading_first_draw_sees_the_damage_cleared`: a `Difference` draw over a cleared
  rect reads the background, not the retained pixels.
- `opaque_background_and_headless_default`: `Opaque(black)` reads black where nothing is drawn,
  and a headless render with no background still reads white.
- `alpha_mode_is_chosen_at_attach`: the alpha mode for each offer, with and without a material.
- `a_window_clears_its_frames_to_the_background_its_surface_can_show`: a window that can show a
  material configures `PreMultiplied` and presents transparent clears; one that cannot configures
  `Opaque`, presents the fallback colour, and warns once per attached surface, again after the
  surface is released and attached again.
- `a_window_slot_shows_a_material_only_where_the_window_can_draw_one`: the slot of a window whose
  material is absent on its device, host or platform shows none.
- `background_change_publishes_and_damages_whole_frame`: an idle window whose `backdrop` turns true
  is owed a frame and presents a new full frame with no other input.
- `a_panicking_background_hook_loses_no_state`: a hook that panics leaves the colour, the snapshot
  and the next publication standing.
- `the_backdrop_follows_every_material_the_host_draws` and
  `backdrop_snapshots_keep_their_wire_values_and_replay`: the headless host's backdrop, and a
  recording's.
- `a_configured_background_is_the_first_frame_s`, `a_window_clears_to_the_colour_its_view_hands_it`,
  `the_window_clears_to_the_theme_surface` and `the_window_clears_to_the_scaffold_background`: the
  colour an application, a view or a theme sets is what the window's frames clear to.
- `the_material_its_windows_open_on_is_kept` and `window_material_on_win32`: a window opens on the
  material the application asked for, and on none unless it did.
- `a_window_shows_the_colour_of_its_frames_where_they_do_not_reach`: the runner passes the colour, the
  first frame's and a later one. `a_window_has_its_colour_where_no_frame_reaches_and_nothing_on_a_material`:
  the pixel, alpha included, a Win32 window lays on its surface.
- `rg "frame::protocol::BACKGROUND|background_clear_value" crates` finds nothing.
- Parity rows for a material window on Windows 11 and macOS.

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
