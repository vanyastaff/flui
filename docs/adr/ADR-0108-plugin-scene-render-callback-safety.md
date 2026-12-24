# ADR-0108: Plugin scenes declare lifetime and font identity boundaries

- **Status:** Accepted (2026-10-03)
- **Date:** 2026-10-03
- **Superseded-by:** [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)
  for the Decision's clause that a change of source replaces the text atlas only: each source has a
  rasterizer and glyphs of its own on the same pages, and a reset drops those of its source.
- **Related:** [ADR-0311](ADR-0311-development-reload-is-a-hook-the-application-installs.md) §3
  (the scene hook whose callback this contract governs);
  [ADR-0094](ADR-0094-hot-reload-through-subsecond.md) (the rejected record that first stated the
  scene callback)
- **Revised:** 2026-11-04 — the pair with ADR-0094 became `Related`, since ADR-0094 is rejected,
  and the scene callback is the method of ADR-0311's scene hook.

## Context

A plugin scene can contain annotated layers holding `Arc<dyn Any + Send + Sync>`
whose destructor vtable belongs to the loaded image. Lending `&Scene` to a safe
callback does not prevent that callback from cloning a layer or its payload.
It can retain the clone across a subsequent reload and execute unmapped code
when it eventually uses or drops that value. The old safe `scene_frame` call
therefore hid an obligation its signature did not establish.

The driver also constructed and returned a scene from safe `poll`. Both current
callers discarded that scene before separately building the frame. Polling the
artifact does not require scene construction.

## Decision

`HotReloadDriver::poll` updates the image and reports successful loading with a
boolean. Scene construction remains the separate unsafe `build_scene` operation.

`scene_frame`, the scene hook's method (ADR-0311 §3), is unsafe. Its caller must ensure the render callback
retains no image-dependent scene data beyond the call. The contract covers
cloned layers and opaque payloads, including on unwind;
the borrowed scene reference alone does not discharge it. `ScenePluginHook`
implements that contract through the SDK seam and drops its local scene before
returning. No layer or scene is made non-cloneable merely to hide the escape.

The Android host supplies only a synchronous callback that lends the scene to the window's raster
slot for one render (`RasterHost::render_immediate` over `RasterExecutor::render_immediate`, ADR-0305 §10).
That engine path ignores annotation payloads and records concrete geometry,
matrices, instances and GPU leases. Its texture cache may retain concrete `Image`
allocations backed by host-compatible byte vectors; these do not carry a plugin's
opaque vtable. Plugin font registry admission must copy font bytes into concrete
owned storage while the source image is live: an erased `FontBlob` can carry a plugin
vtable or a borrowed slice into its read-only data even for bundled fonts. The
existing loader ABI handshake remains required for shared Rust values.

Font blob IDs come from an image-local counter. Copying bytes establishes
ownership but does not distinguish two images that issue the same face ID for
different fonts. A scene hook therefore starts with a pending font reset and
requests another after every successfully loaded replacement image. The
callback receives that request and acknowledges it only after rendering
succeeds. Refusal, an unavailable scene, or unwind preserves the request.

The renderer distinguishes ordinary and plugin font sources. It replaces the
whole text atlas, including the rasterizer's registry and cached glyph bitmaps,
when changing sources or receiving a reset request. This happens between
frames, before damage planning or command recording. Both managed ordinary
frames and plugin frames use the same source selector; a transition owes full
repaint even when the scene differ reports no damage. Submitted GPU commands
own their previous resources, so replacing the atlas requires no GPU wait.
Warm frames within one image keep their atlas and perform no font copy or hash
merely to establish image identity. Ordinary registries retain the original shared
font source, preserving the weak-cache blob identity contract in ADR-0416 §4.
Only the plugin atlas uses `FontRasterizer::with_owned_fonts`, which constructs
`FontRegistry::with_owned_sources`; returning to ordinary scenes restores the
shared-source policy alongside the atlas.

## Evidence and limits

`flui-view`'s `tests/ui/scene_frame_is_unsafe.rs` rejects a safe caller, including through a
trait object. `scene_frame_default_never_calls_render` and the absent-plugin hook
test retain their existing behavior with explicitly justified unsafe calls.
`polling_an_unavailable_plugin_reports_no_change` pins the safe polling result.

`registered_fonts_release_the_source_and_keep_rasterizing` checks source
retirement and subsequent glyph pixels in the explicit owning registry.
`a_held_blob_keeps_its_keys_across_a_prune` preserves the ordinary registry
contract: its shared source keeps the shaper cache's blob ID alive. `scene_frame_reset_recovery_matrix`
checks the actual hook's first-image, replacement, refusal and panic paths.
Three rows of `parley_runs_read_back` render different fonts under identical
face/glyph keys, start from `NoDamage`, and compare the transitioned frame with
a fresh capture. Their ID remapping lives only in painting's testing support:
the production API deliberately cannot inject an image-local blob counter.
These headless rows exercise the shared source selector; windowed entry-point
wiring is inspected separately and still needs native smoke coverage.

Inspection of the engine covers the Android host callback, `SwapchainFrame` scene
borrowing, the borrowed layer walk, the annotation branch, draw segments and
texture-cache image keys. A future renderer that retains opaque plugin values
must revise its ownership and this safety proof before calling the hook. Native
Android reload execution is not verified on the Windows development host.

This is an explicit boundary contract, not automatic image leasing. Arbitrary
third-party callbacks must establish the same lifetime ordering themselves.
