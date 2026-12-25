# ADR-0528: Text takes the stripes of its display where the place under it is opaque

- **Status:** Accepted (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0475](ADR-0475-text-stays-grayscale-and-lcd-coverage-waits-on-an-opaque-target-known-at-record-time-and-an-unmixed-presentation.md)
  (text is grayscale everywhere)
- **Related:** [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (the grid route, the only one with stripes),
  [ADR-0471](ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)
  (the coverage correction, now by channel), [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md)
  (dual-source blending), [ADR-0469](ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)
  (a material window clears to transparent),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (kept recordings)

## Context and problem statement

An LCD panel shows a pixel as three stripes. Text that gives each stripe its own coverage has three times
the horizontal resolution, which at one device pixel a logical pixel is the difference between a sharp
stem and a soft one. The default text of Windows and of a Linux desktop set to `rgba` is drawn so, and a
FLUI window beside them looks blurred.

It is right only while each stripe's coverage reaches its own stripe:

- the place under the glyph is opaque, since three coverages do not make one alpha;
- what the glyph is drawn on is shown pixel for pixel, not scaled, blurred or turned;
- nothing mixes the channels on the way to the display;
- the order of the stripes is the panel's, and the user wants them.

ADR-0475 refused stripes because a run is recorded, and its glyph keys chosen, before anything knows where
it will be drawn: on the window, in a translucent group or in the input of a blur, and a recording kept from
one frame is replayed in another. It asked for a property that keeps a subtree out of every layer. Others
decide by the window or the layer: GPUI draws stripes only in a window whose whole background is opaque, so
in none on Mica; Chromium refuses a layer for a background that is not opaque, a filter, a running transform.

What has to be known when, for a run to take stripes wherever they are right and nowhere else?

## Decision drivers

- No fringe is ever wrong: on doubt a glyph is grayscale.
- Text on an opaque card in a Mica window, or in an opaque group, is as sharp as in an opaque window.
- A display without stripes pays nothing: no pipeline, no memory, no pixel of its frames changes.
- A change of the place under a text (a fade, a scroll over another colour) rasterizes nothing.
- A dual-source blend is one draw whatever the colours; WebGL2 and some GLES devices have none.

## Considered options

1. The mask holds both answers, and the frame picks one for each glyph by the place under it.
2. A subtree is promised at record time never to enter a layer (ADR-0475's condition).
3. Stripes by window: all of a window whose background is opaque, none of another.
4. A second key and a second raster of the glyphs once a layer turns out to be opaque.

## Decision

Chosen option: 1.

### §1 One mask, three coverages, the middle one is grayscale

A glyph on the device grid is rasterized for a striped display with the outline shifted by a third of a
pixel each way: `GlyphContent::Subpixel`, four bytes a texel, the coverage of the left, middle and right
stripe in red, green and blue. This is FreeType's Harmony, which it documents as equal to ClearType with the
light filter and immune to fringes, since a shift does not change how much is covered. The left stripe is the
outline moved to the right by a third, the right stripe the outline moved to the left. The three are
rasterized one by one, each as the grayscale mask is and in its own box, and laid into the box that holds
them all. So **green is the grayscale mask, byte for byte, and nothing outside its box**: a quad that draws
green alone is the glyph every other display shows.

`GlyphKey::with_subpixels` asks for it. The order of the stripes is not in the key: a window on an RGB panel
and one on a BGR panel share the glyphs. The mask lies on the atlas's existing four-byte page.

### §2 The frame picks by the place

The glyph batch records which glyphs hold stripes. Once a frame is recorded and before its runs are joined,
where `DrawBatcher::settle_fills` picks the route of the fills, `settle_text` walks each target's runs in
painting order and keeps its **opaque place** (`OpaquePlace`). A glyph with stripes whose quad, cut by its
scissor, lies inside the opaque place takes them; any other is drawn from green. The place

- begins as the whole target where the frame clears it to an opaque colour and as nothing where to a
  transparent one, as a group's is. A partial frame clears each damaged rectangle and draws the scene in it
  anew, so each `PartialRectRun` is walked by itself and begins with its rectangle. A glyph is asked for by
  its part on the target, so one across the window's edge is no different;
- gains each filled box in an opaque solid colour that stands upright, cut by its scissor. Of a box with
  rounded corners it gains the box that touches each corner's arc at its middle, 0.293 of the radius in from
  each side; one with elliptical corners adds nothing. A box under a rounded clip its instance names
  (`ClipForm::Slot`) adds what the clip holds of it whole (`ClipSlot::part_held`), and one under a mask
  (`ClipForm::Mask`, asked of the run, since the instance does not tell) nothing;
- loses the reach of what may lower the destination's alpha: a draw or a group in a blend mode of the
  classes `Replacing` and `Masking`, in `DstOut` or `Xor`. A backdrop filter works on a copy and composites
  it in its own mode, so frosted glass over an opaque card leaves the card opaque. An opaque box painted over
  such a hole closes it.

At most sixteen boxes are kept. One inside another is not added, and the smallest goes when there is no
room, so the sheet under a page stays. Past sixteen holes the last two become one.

The walk also knows how a target is shown, since it reads the frame's own list. There are no stripes in the
input of an image filter, a surface of a 3D scene or a mesh, a group with filters, and a group composited in
`Hue`, `Saturation`, `Color` or `Luminosity`, which compute one channel from the three. Any other group is
composited one to one on whole pixels and its opacity weighs all channels alike, so inside it the rule is the
same. What a later draw of the same target reads is asked first: a glyph that meets the reach of a backdrop
filter other than a plain blur, or of a shape in one of those four modes, is grayscale. The reach of a filter
is what it writes and what its chain reads to write it, so a magnifier reaches the text under its lens and the
text it shows there. A plain blur keeps each stripe's share of the light and spreads it over pixels, so text
under it may keep its stripes, unless a draw that mixes channels reads in turn what the blur wrote.

A kept recording holds the glyphs with stripes and no choice: each frame that splices it chooses anew.
`AmbientKey` says whether a recording was made for stripes, so a window that moves to another kind of
display records its text once more.

### §3 One pipeline for every glyph of a striped window

In a segment with a glyph that takes stripes, every glyph is drawn by the pipelines' striped twin, which
writes the colour and, as the second source, the alpha times the coverage by channel; the blend stage
multiplies the two (`Src1`, `OneMinusSrc1`), as it multiplies by the alpha without stripes, so a colour wider
than sRGB meets a target of whole numbers in the same way. A grayscale glyph, a colour image and a distance
field write one value three times, which is what they blended before. So a run is one draw, whatever its
colours and places.

`Glyph`, `GlyphUnclipped` and `GlyphGradient` have a twin in each pass they have a pipeline in, and the two
compact ones of the early-Z pass have one: eleven. They are built ahead of the frame (ADR-0513) once a window
is given an order of stripes, those of a page of text first, and none is built for a format no striped window has.

The correction of ADR-0471 goes by channel for a glyph with stripes, as Skia's `preBlend` does: red's
coverage by the row of the text's red, and so on. Grayscale keeps the row of the luma.

A device without `DUAL_SOURCE_BLENDING` draws grayscale. ADR-0103 forbids an optional feature to decide
what a paint operation means; stripes are not part of it but a property of the output, which the user's
own setting switches off too. The portable forms were weighed: a blend constant is a draw a colour, so a
page of highlighted code is hundreds; two passes (`dst * (1 - a)`, then `+ a * c`) are wrong where two
glyphs overlap. The devices they would serve are GLES on Linux, since a browser and a phone name no order.

### §4 Who says that a window has stripes

Two parties know a part each, and one place puts the parts together. `SubpixelOrder` is `Rgb` or `Bgr`, left
to right as the user sees the screen.

- **The display says what stripes it has.** `DisplayDescription::subpixels` is
  `Result<Option<SubpixelOrder>, CapabilityAbsence>`: `Ok(None)` where none stand side by side, for a pixel of
  another shape or a panel turned by a quarter, and an absence where the host cannot tell. Where the system
  tells the panel's own order, as Wayland does, the host turns it with the panel: stripes one above another
  stand side by side once it is turned.
- **The user says what they want.** `SystemPreferences::text_smoothing` is `Grayscale`, or `Subpixel` with the
  order the setting names beside the wish; none where the system has no such setting.
- **`WindowDisplay::text_stripes` answers for a window.** `Grayscale` is none. Else the display's order stands,
  and the one named beside the wish only for a display that does not tell.

A window takes that answer only while its pixels are the display's: the scale it is laid out for is the scale
of its display, within 1/256, since a display's may be told as a quotient of whole sizes. A window at another
scale is stretched by the window system, as Wayland stretches the buffer of one on a scaled output that cannot
take a fraction. There are none either from two device pixels a logical pixel on, where the stripes are too
fine to be missed. The UI runtime holds all of it (`UiRuntime::window_text_stripes`), so no host has the rule.

| Host | The display | The user |
|---|---|---|
| Windows | the pixel geometry of `IDWriteFactory::CreateMonitorRenderingParams`, `Ok(None)` on a turned monitor, since nothing says whether the geometry is the panel's or the picture's | `SPI_GETFONTSMOOTHING`, and `SPI_GETFONTSMOOTHINGTYPE` equal to ClearType |
| X11 | `Xft.rgba`; `Ok(None)` with `Xft.antialias` off, and on a monitor its CRTC turns, mirrors or scales, since toolkits draw that one order on every monitor and nothing says of which it is | the same resources, which a desktop that is not GNOME sets too; its portal may answer with GNOME's default, so it is not asked |
| Wayland | `wl_output`'s subpixel and transform | the settings portal: GNOME's `font-antialiasing` (`rgba`) and `font-rgba-order` |
| macOS, iOS, Android, web | absent: the systems draw grayscale, or name no order | none |

The renderer takes the answer a window at a time, ahead of its next frame (`SlotChange::Subpixels`), and uses it while the frame reaches the screen unmixed (`OutputEncoding::Identity`). A change is a full frame.
A frame that no window shows (an image of a subtree, a headless frame) has no stripes unless a test asks; a
snapshot of a window is a copy of the image it shows, stripes and all.

### Consequences

- Good, because text on a low-density striped display is as sharp as the system's own, also in a window on
  Mica where it stands on an opaque card.
- Good, because nothing is promised at record time, and a wrong guess cannot be recorded.
- Bad, because a glyph takes three passes of the rasterizer and four bytes a texel on such a display.
- Bad, because text that fades in a group without a background is grayscale during the fade and changes
  its look at the end. A group of few draws apart from each other is folded into them and is not concerned.
- Bad, because the text a magnifier shows is grayscale while it is over it.
- Bad, because ADR-0103's rule now has an exception, which that record names.
- Bad, because a window that lies on two displays of one scale has the order of the one it names, and an X11
  window that a Wayland compositor stretches does not know it.
- Neutral, because a partial frame may cut a glyph that stands half on an opaque box, and may meet fewer boxes
  than the whole frame keeps: it can draw stripes where the whole frame draws grays. Both are right for their
  pixels. In a window with an opaque background it takes a hole, or a draw that mixes channels, that meets
  only the part of the glyph outside the damage.

### Confirmation

- `glyph_masks_are_one_channel`: over sizes, quarter bins, weights, slants and variations, the mask of a key
  without stripes has one channel and is the green of the same key with them.
- `the_left_stripe_covers_what_lies_left`: an edge that covers the left third of a pixel fills red first.
- `text_takes_stripes_where_its_place_is_opaque`, in both orders, against the CPU's blend by channel. Stripes:
  an opaque window, a card in a transparent one, a rounded card, a sheet under more boxes than are kept, text
  under a rounded clip and across its curve, a card under one, a hole closed again, a group with a background,
  a filtered backdrop and a magnifier beside the text, frosted glass on a card under the text, a plain blur
  over the text, a group, a blurred path, a shape and a backdrop in `Hue` under it, a pass of four samples, a
  gradient that keeps the alpha, a colour outside of sRGB, a glyph
  across the window's edge, and of two glyphs the one that is not across the card's edge. Grays: a transparent
  window, a translucent card, a ring, a rounded clip's corner over a card, a card under two such clips and
  under a path clip, a hole cut by `Clear`, by a gradient, an image, a path, a mesh, a blurred path, a
  backdrop and a group, text that a dilation, a blur before a colour matrix or a magnifier reads from beside
  it, a group without a background, one in `Hue`, a filtered one, a blurred one, text under a colour backdrop
  filter and under a shape or an image in `Hue`, a turned text. The text's channels lie in three rows of the correction.
- `each_glyph_shader_draws_the_stripes`: the five pipelines, each by its name, two with a clip across the glyph.
- `a_partial_frame_draws_text_as_the_whole_frame_does`, on an opaque window and on a transparent one.
- `the_grays_of_a_striped_window_are_those_of_any`: a turned text, a shadow, a colour glyph and a colour
  outside of sRGB, within one step.
- `a_kept_recording_takes_stripes_by_the_place_it_is_replayed_in`: nothing is rasterized again.
- `a_format_without_stripes_builds_no_twin`, and `a_window_is_ordered_the_pipelines_of_its_displays_stripes`.
- `text_takes_the_stripes_of_a_display_whose_pixels_are_the_window_s`: the wish, the display and the two scales.
- `a_monitor_shows_the_stripes_of_the_resources_as_it_stands` and
  `the_x_resources_and_not_the_portal_say_how_text_is_smoothed_on_x11` (X11), `an_output_shows_its_stripes_as_it_stands`
  (Wayland), `pixel_geometries_map_to_the_stripes_of_an_upright_display` (Windows) and the portal's table.
- `a_window_s_text_follows_the_stripes_of_its_display_and_the_user_s_wish`: the slot is told before the frame, once.
  `another_smoothing_of_text_asks_for_a_frame`: a changed wish draws one without any other cause.
- Runs on Windows, a drag of the window's edge among them, on X11 and on Wayland with a real panel: the row
  "Text in the stripes of the display" of `docs/platform-parity.md`.

## Pros and cons of the options

### 1. Both answers in the mask

- Good, because the choice is made where the answer is known, for each glyph, at the cost of a box test.
- Good, because it costs one mask and one draw.
- Bad, because grayscale glyphs of a striped window take four bytes too.

### 2. A promise at record time

- Good, because a run knows what it is when it is recorded.
- Bad, because every compositor path has to honour it, and an application has to know to ask.

### 3. By window

- Good, because it is one flag.
- Bad, because the default window of Windows 11 is on Mica and gets none, and a translucent group in an
  opaque window gets fringes.

### 4. Two keys

- Good, because grayscale text keeps one byte a texel.
- Bad, because a fade over a card rasterizes the text at its start and at its end.

## More information

Read 2026-12-24: FreeType, [Subpixel Rendering](https://freetype.org/freetype2/docs/reference/ft2-lcd_rendering.html);
Chromium `cc/raster/lcd_text_disallowed_reason.h`; WebRender `doc/text-rendering.md`; zed-industries/zed#45423;
Skia `src/core/SkMaskGamma.h` (`preBlend`).
