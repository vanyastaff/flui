# ADR-0233: External textures fed through a presentation registry

- **Status:** Accepted (2026-10-17)
- **Date:** 2026-10-17
- **Superseded-by:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §8 for the path of a frame to the screen only: a frame wakes the runtime, whose next frame
  publishes the held version with it, and the `Texture` widget neither listens nor rebuilds;
  the registry, its ids, its updates and the slot's uploads stand;
  [ADR-0440](ADR-0440-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md)
  for the kind of a frame only: a frame is a CPU image or a GPU surface a producer lends
- **Related:** ADR-0078 (lifecycle capabilities), ADR-0115 (image source regions)

## Context

The engine could draw imported textures (`ExternalTextureRegistry`, `TextureLayer`,
`Canvas::draw_texture`), but nothing outside the engine could import one: `flui-app`
had no path to the renderer's registry, ids were chosen by callers, and nothing
repainted when only a texture's contents changed, because an unchanged UI submits
no scene.

## Decision

`flui_layer::TextureRegistry` belongs to one presentation and is reached by widgets
through `LifecycleContext::texture_registry`. `register()` issues a
`TextureRegistration` whose `TextureId` is never issued again; exhausting ids
refuses permanently. The registration is owned: `submit_frame(Image)` hands over the
next frame from any thread, and dropping it retires the id. A frame is a CPU image
(straight-alpha, encoded-sRGB RGBA8), which the slot uploads, or a GPU surface the
producer lends with `submit_surface(ExternalSurface)`, which the slot's device samples
in place and returns when the GPU has run the frames that sampled it (ADR-0440).

A frame's path to the screen is ADR-0304 §8's: the registry holds it as its id's pending
frame and wakes the runtime, whose next frame publishes the version it holds when that
version draws the texture, and the raster host takes the frame with the publication. The
`Texture` widget neither listens nor rebuilds.

The registry's updates (the newest frame per texture, and the retired ids) travel to
the raster side. A retired id is unregistered at once.

A slot of the GPU context (ADR-0305) receives them with its frame's snapshot. It keeps
each frame as its texture's waiting image, and uploads the waiting images only when it
is about to draw: `write_texture` holds staging memory until a queue submission, and a
hidden slot submits nothing. A frame that wrote and then submitted nothing flushes the
writes. A frame of the same size replaces the allocation in place, and a resized one
re-registers it. A frame the device refuses at upload leaves the image drawn before,
with a warning. The slot keeps the drawn image of each live texture and uploads them
again on a rebuilt device.

The per-window renderer, which the desktop and mobile runners still build, takes the
updates before each frame and uploads them at once. It keeps the newest frame of each
live texture and uploads them again after rebuilding its painter (device recovery,
surface format change), which drops imported allocations.

## Verification

`texture_registry` (flui-layer) pins unique ids, newest-frame delivery, retirement and a
wake run outside the registry's lock. `registry_frames_upload_replace_resize_and_retire` (flui-engine)
reads back each upload path and the retired id's refusal.
`a_frames_texture_updates_apply_before_it_whether_shown_or_superseded` (flui-engine) pins the
raster executor's ordering. The `external_textures` rows of `frame_pacing_and_pump_matrix`
(flui-runtime) pin a cross-thread frame reaching the raster side and unmount retiring
the texture, and `harness_texture_fills_its_box_and_repaints_on_another_texture` pins the
render object. The re-upload after a device rebuild is not exercised by a test.
