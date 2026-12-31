# ADR-0473: A still 3D scene keeps its resolved image in its window's cache, and composites pixel-exact at rest

- **Status:** Implemented (2026-12-18)
- **Date:** 2026-12-17
- **Revised:** 2026-12-25: §2 keeps no image that memory left with fewer samples
  ([ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md) §3)
- **Revised:** 2026-12-30: §3, a picture on whole pixels is drawn in the pass of the page
  ([ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md) §4)
- **Related:** [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  (a scene is prepared on an encode worker, or in place by the walk),
  [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (instanced batches and WBOIT),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger, its classes and its `DrawTick`),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (snapping to the device grid at rest)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| Preparing a `Scene3d` runs the shadow map (1024²), the PBR pass at MSAA 4 with its own depth, and WBOIT, then resolves into a pooled texture of the surface's format | `crates/flui-engine/src/scene3d.rs:52-55`, `scene3d/pbr.rs:41-118` |
| Both the encode worker's path and the in-place path prepare through `prepare_scene3d`; a card scene renders through `render_card_scene3d` | `scene3d.rs:136-226`, `scene3d/ahead.rs:11-12`, `scene3d/cards.rs:27` |
| The resolved texture goes back to the pool after it is composited | `scene3d.rs:268-272` |
| A sampled compositor track makes the slot's frame a full frame | `crates/flui-engine/src/executor.rs:1520-1523` |
| A partial frame walks only what its damage reaches, so a scene its damage misses is not prepared | `frame/damage.rs:11-16`; `DrawOp::Spatial` bounds, `crates/flui-painting/src/display_list/command_ops.rs:437` |
| The camera aspect comes from the scene's logical size, not its pixel size | `scene3d/pbr.rs:154-155`, `scene3d/cards.rs:37-43` |
| A scene's material may draw a 2D display list, which may hold an external texture (`Scene3d::has_texture`) | `crates/flui-painting/src/scene3d/scene.rs:625-637` |
| An axis-aligned scene composites with a linear filter at its float origin | `scene3d.rs:244-266` |
| `SpatialOp::opacity` is always `1.0` | `scene3d/record.rs:199` |
| A side above `min(max_texture_dimension_2d, 4096)` is clamped, in three places (a scene's viewport, a card's surface, a material's live picture surface), and the image is drawn magnified | `scene3d/record.rs:55-68,109-110,214` |

So an unchanged scene runs all its passes again on every full frame, which any animated track
elsewhere in the window causes, and on every partial frame whose damage reaches it: a hover or a
tooltip over it, for example. An axis-aligned scene at a fractional origin is resampled.

The question: when may a frame reuse a scene's image, who owns it, and how does an axis-aligned
scene land without resampling?

## Decision drivers

- **A still scene runs no 3D pass on a full frame or under damage.**
- **A kept image is never stale:** the key holds every input the image depends on.
- **Bounded by the ledger's budget,** owned per window.
- **An animating scene pays no memory for images it never reuses.**
- **At rest, an axis-aligned scene lands pixel for pixel.**

## Considered options

1. Re-render on every frame that walks the scene.
2. Keep the resolved image in the window's cache under a key of the scene's content, logical
   size, pixel size and format; admit it on its second render in a row; composite at rest on
   whole pixels.
3. As 2, but key by the minted scene id alone and admit on every miss.
4. Draw an axis-aligned scene straight into the frame's attachment.
5. Share only the shadow map between frames.

## Decision

Chosen option: 2.
- **Option 3:** an id changes whenever a widget rebuilds an equal scene, and an orbiting camera
  would fill memory with images nobody reads.
- **Option 4:** nothing would be kept between frames. A multisampled resolve also replaces the
  pixels of its target instead of blending over them, and WBOIT needs its own targets anyway.
- **Option 5:** it removes one pass of three.

Raster caches in other engines admit on reuse rather than on first draw: Flutter's raster cache
caches a picture only once it has been drawn in several frames (`access_threshold`, 3 by default,
in `engine/src/flutter/flow/raster_cache.h:141` on `master`).

### §1. Which scenes take part, and their key

Only a `Scene3d` takes part when every material draws an `Image` or a solid colour, and the
device draws 3D. A scene with a 2D display-list surface, a layer surface or an external texture
renders every frame, and so does a card scene.

```rust
// crates/flui-engine/src/scene3d/kept.rs
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SceneImageKey {
    content: u64,                // Scene3d::content_hash(), computed once per value
    logical: (u64, u64),         // the logical size's f64 bits: camera aspect
    px: (u32, u32),              // the image in device pixels, after the clamp
    format: wgpu::TextureFormat, // the format the scene resolves into
    headroom: u32,               // effective headroom bits (`1.0` unless a material is HDR or gain-mapped)
}
```

`Scene3d::content_hash` hashes everything `PartialEq` compares: the camera, the instances (mesh
and image identities, materials, transforms), the lights, the environment, the MSAA count and the
clear colour. It is computed once and kept in the scene's allocation. A hit also compares the kept
scene with `PartialEq`, so a hash collision renders again.

### §2. Lookup, admission and ownership

- **The lookup is in `prepare_scene3d`,** which both paths call. A hit skips the shadow, PBR and
  WBOIT passes and returns the kept image to composite.
- **Admission on the second render.** A miss renders the scene. Its key is remembered for the
  slot, and the image is admitted only when that key was also rendered in the slot's previous
  frame that walked the scene. A still scene renders twice, then hits; a scene whose camera moves
  every frame is never admitted.
- **After the submission.** An image enters the cache only after its frame's submission
  succeeds, and only when its recording skipped no mesh, material or pipeline and drew at the
  samples the scene asks for and the device draws. A frame that fails or unwinds leaves nothing keyed.
- **Owned by the slot.** The kept images belong to the window's slot, not to the painter that
  windows share. They are charged to the ledger's cache class under a new `flui_foundation::MemoryHolderKind`
  variant, `SceneImages`.
  They age by `DrawTick` like other cache entries (120 ticks), a hit marks the tick, and the
  budget evicts the oldest first. A scene that a partial frame does not walk keeps its image.
  Each draw or memory pass of the painter lends it every slot's cache, and takes them back on
  every exit. While no painter exists, after a frame that faulted or unwound, the ledger that
  painter left reads the caches in place: the engine's memory still counts them, and a
  `Critical` notice or an out-of-memory fault still releases them.
- **Dropped on loss or headroom change.** A device loss or a reconfigure that changes the slot's
  headroom drops them all, retiring their bytes on the ledger (ADR-0477 §3); a format change leaves
  them to miss and age out.

### §3. Pixel-exact at rest

When the scene's transform keeps ADR-0425's `Direct` grid, at rest or moving by a pure
translation, its quad is snapped as ADR-0425 snaps content edges: both edges are rounded to whole
device pixels. The scene renders at the snapped size and composites with `FilterMode::Nearest`. A
moving pure translation moves the snapped quad by the whole device pixels of ADR-0425's carry, so
a sliding scene stays sharp and steps by whole pixels, as the 2D content beside it does. A moving
scale, rotation or shear takes the grid off, and the scene composites through the linear, mapped
path, its sides covered in part like an image's (ADR-0559). A quad wider or taller than the size limit (§4) is not
snapped: its image, drawn at the limit, is magnified linearly. Wherever it lies, the quad is drawn in the pass of what
surrounds it (ADR-0429 §4).

### §4. Opacity and the size limit

- **Opacity.** `SpatialOp::opacity` is removed. A group's opacity reaches a scene through its
  layer, as it does for every other draw.
- **The size limit** stays `min(max_texture_dimension_2d, 4096)` a side. A 4096² scene at MSAA 4
  in `Rgba16Float` already needs 512 MiB for its multisampled colour. Tiling, which ADR-0457 uses
  for oversized images, would need a frustum per tile and a shadow map each. Each clamp, at each
  of its three sites (a scene's viewport, a card's surface, a material's live picture surface),
  counts under `scene3d_viewports_clamped` in the frame report, and the first clamp warns once
  per slot.

### Targets

| Target | Bar | Held by |
|---|---|---|
| 3D passes in a full frame forced by a track elsewhere, over a still admitted scene | 0 | `a_still_scene_runs_no_pass_on_a_track_frame` |
| 3D passes in a partial frame whose damage overlaps a still admitted scene | 0 | `a_still_scene_runs_no_pass_under_overlapping_damage` |
| Images kept for a scene whose camera changes every frame | 0 | `an_orbiting_scene_is_never_admitted` |
| An axis-aligned scene at rest at a fractional origin and size against its own render | equal texel for texel | `an_axis_aligned_scene_composites_pixel_exact_at_rest`, `a_scene_under_a_device_scale_composites_pixel_exact_at_rest` |
| A scene sliding by a pure translation against its own render | equal texel for texel | `a_sliding_scene_composites_pixel_exact` |
| A kept image's composite against the frame that rendered it | equal texel for texel | `a_kept_image_composites_what_its_render_drew` |

### Consequences

- Good, because a still scene costs one quad of the page on every frame after its second.
- Good, because an axis-aligned scene at rest keeps sharp edges.
- Bad, because a still scene renders twice before it is kept.
- Bad, because a kept image holds memory until it ages out or the budget evicts it.
- Bad, because scenes with 2D surfaces, layer surfaces or external textures, and card scenes,
  gain nothing until their content has a key of its own.

### Confirmation

- `a_still_scene_runs_no_pass_on_a_track_frame` and
  `a_still_scene_runs_no_pass_under_overlapping_damage`: counting tests on the third frame.
- `an_equal_rebuilt_scene_hits`: a new `Scene3d` value with equal content hits.
- `a_changed_camera_renders_again` and `a_new_logical_size_renders_again`: the same pixel size at a
  different logical size misses.
- `an_orbiting_scene_is_never_admitted`.
- `a_failed_frame_keys_nothing` and `an_unwound_frame_keys_nothing`; `an_incomplete_render_is_never_kept`,
  a row for each check of a complete render.
- `a_key_collision_misses` and `a_scene_drawn_twice_in_a_frame_renders_once`.
- `a_scene_with_a_display_list_surface_is_never_kept`.
- `two_windows_keep_their_own_images`.
- `the_ledger_counts_the_kept_images_under_their_holder`,
  `a_budget_eviction_renders_the_scene_again`,
  `eviction_takes_the_image_used_longest_ago_across_slots` and
  `an_idle_image_ages_out_and_one_in_use_stays`.
- `a_torn_painter_leaves_the_kept_images_counted_and_reclaimable`.
- `a_detached_slots_images_retire_through_the_ledger` and `a_new_device_drops_the_kept_images`.
- `an_axis_aligned_scene_composites_pixel_exact_at_rest`,
  `a_scene_under_a_device_scale_composites_pixel_exact_at_rest`,
  `a_sliding_scene_composites_pixel_exact`, `a_scene_under_a_moving_scale_composites_linear` and
  `a_scene_past_the_size_limit_composites_linear`.
- `a_kept_image_composites_what_its_render_drew`.
- `a_clamped_scene_is_counted_each_frame_and_warned_once`.

## Pros and cons of the options

### 1. Re-render

- Good, because nothing changes.
- Bad, because every full frame pays every pass.

### 2. Content key, second-render admission, per-window cache

- Good, because a still scene costs one composite, and an animating one costs no memory.
- Bad, because a scene renders twice before it is kept.

### 3. Id key, admit on every miss

- Good, because it is simpler.
- Bad, because equal rebuilt scenes never hit, and animating scenes fill the cache.

### 4. Straight into the attachment

- Good, because there is no intermediate image when nothing else forces one.
- Bad, because nothing is kept, and a resolve replaces the pixels it should blend over.

### 5. Share the shadow map

- Good, because shadows are kept.
- Bad, because PBR and WBOIT still run.
