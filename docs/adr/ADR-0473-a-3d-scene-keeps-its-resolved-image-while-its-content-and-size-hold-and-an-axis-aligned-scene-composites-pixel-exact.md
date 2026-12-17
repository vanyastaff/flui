# ADR-0473: A 3D scene keeps its resolved image while its content and size hold, and an axis-aligned scene composites pixel-exact

- **Status:** Proposed (2026-12-17)
- **Date:** 2026-12-17
- **Related:** [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  (a scene is prepared on an encode worker and handed over as a resolved texture),
  [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (instanced batches and WBOIT),
  [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)
  (live surfaces),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the memory ledger)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| Each frame that draws a `DrawOp::Spatial` runs the shadow map (1024²), the PBR pass at MSAA 4 with its own depth, and WBOIT, then resolves into a pooled texture | `crates/flui-engine/src/scene3d.rs:52-55`, ADR-0432, ADR-0434 |
| The resolved texture goes back to the pool after it is composited | `crates/flui-engine/src/scene3d.rs:268-272` |
| A `Scene3d` re-mints its id on every builder change, camera included, so the id names its content | `crates/flui-painting/src/scene3d/scene.rs:26,474-541` |
| A scene's live surfaces are recorded each frame as isolated 2D recordings | `crates/flui-engine/src/scene3d.rs:57-82` |
| An axis-aligned scene composites with a linear filter at its float origin | `crates/flui-engine/src/scene3d.rs:244-266` |
| `SpatialOp::opacity` is always `1.0` | `crates/flui-engine/src/scene3d/record.rs:199` |
| A viewport side above `min(max_texture_dimension_2d, 4096)` is clamped, and the image is drawn magnified over the full quad | `crates/flui-engine/src/scene3d/record.rs:55-68,214` |

So a blinking caret beside an unchanging 3D view re-renders the whole scene every frame. An
axis-aligned scene at a fractional origin is resampled and its edges soften. Oversized scenes are
magnified without notice.

The question: when does a frame skip a scene's passes, how does an axis-aligned scene reach the
frame without resampling, and what does an oversized scene report?

## Decision drivers

- **A frame whose scene did not change runs no 3D pass.**
- **An axis-aligned scene lands pixel for pixel.**
- **Retained images are bounded** by the one memory ledger.
- **No hidden degradation:** a clamp is counted.

## Considered options

1. Keep re-rendering every frame.
2. Keep the resolved image under a key of the scene's content, its pixel size and its working
   format, charged to the ledger; composite an axis-aligned scene at whole pixels with nearest
   sampling.
3. As 2, and draw an axis-aligned scene straight into the frame's attachment with a depth of its
   own, without a resolved image.
4. Re-render, but share the shadow map between frames when lights and instances hold.

## Decision

Chosen option: 2. It removes all three passes for an unchanged scene, which option 4 does only for
one. Option 3 cannot keep its result between frames. A multisampled resolve also replaces the
pixels of its target instead of blending over them, and WBOIT needs its own targets either way,
so the drawing straight into the attachment that option 3 promises would still need an
intermediate image.

### §1. The retained image

```rust
// crates/flui-engine/src/scene3d/retained.rs
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SceneImageKey {
    scene: NonZeroU64,           // Scene3d / CardScene3d id: content and camera
    px: (u32, u32),              // the viewport in device pixels
    format: wgpu::TextureFormat, // the working format (ADR-0470)
    surfaces: u64,               // fold of the live surfaces' content fingerprints, 0 without any
}
```

A prepared scene looks its key up before it is prepared on the encode worker. A hit skips the
shadow, PBR and WBOIT passes and composites the kept image. A miss renders as today and keeps the
image under its key.
- A scene with a live surface or card surface takes part only when each surface has a content
  fingerprint of its recording. A surface with none makes the scene render every frame, as today.
- An image is kept while some frame draws its key. One not drawn this frame is released at the end
  of the frame, so a window holds at most the images of the scenes it draws.
- Each kept image is a holder of ADR-0461's ledger under the retained class, and under pressure it
  is evicted like any other, so the next frame renders again.
- A device loss or a working-format change drops every kept image.

### §2. An axis-aligned scene composites pixel-exact

An axis-aligned quad whose device size equals the image's size is placed at its origin rounded to
whole device pixels, and sampled with `FilterMode::Nearest`. Any other quad keeps the linear,
mapped composite. The scene is not drawn into the frame's attachment.

### §3. Opacity and the size limit

- `SpatialOp::opacity` is removed. A group's opacity reaches a scene through its layer, as it does
  for every other draw.
- The limit stays `min(max_texture_dimension_2d, 4096)` a side: a scene of 4096² at MSAA 4 in
  `Rgba16Float` already needs 512 MiB for its multisampled colour alone. A clamped scene is drawn
  magnified as today, counted under `scene3d_viewports_clamped` and warned once per scene id.

### Targets

| Target | Bar | Held by |
|---|---|---|
| 3D passes in a frame whose only change is 2D damage beside an unchanged scene | 0 | `an_unchanged_scene_runs_no_pass_under_nearby_damage` |
| An axis-aligned scene at a fractional origin against its image | equal texel for texel | `an_axis_aligned_scene_composites_pixel_exact` |
| Kept images after a scene leaves the frame | 0 at the frame's end | `a_scene_not_drawn_releases_its_image` |

### Consequences

- Good, because a steady 3D view costs one composite per frame.
- Good, because an axis-aligned scene keeps sharp edges.
- Bad, because a kept image holds its memory while the scene stays on screen.
- Bad, because a scene with a live surface that has no fingerprint gains nothing.
- Neutral: a clamp still magnifies, now counted.

### Confirmation

- `an_unchanged_scene_runs_no_pass_under_nearby_damage`: a counting test; the second frame
  records no shadow, PBR or WBOIT pass.
- `a_changed_camera_renders_again`: `with_camera` gives a new id, and the next frame renders.
- `a_resized_viewport_renders_again`.
- `a_live_surface_change_renders_again`: a surface's recording changes and the scene renders.
- `an_axis_aligned_scene_composites_pixel_exact`.
- `a_scene_not_drawn_releases_its_image`.
- `a_ledger_eviction_renders_the_scene_again`.
- `an_oversized_scene_is_counted_once`.

## Pros and cons of the options

### 1. Re-render every frame

- Good, because nothing changes.
- Bad, because every frame pays every pass.

### 2. Keep the resolved image; pixel-exact composite

- Good, because an unchanged scene costs one composite.
- Bad, because an image stays in memory, bounded by the ledger.

### 3. Draw straight into the attachment

- Good, because there is no intermediate image when nothing else forces one.
- Bad, because nothing is kept between frames, and a resolve replaces pixels it should blend over.

### 4. Share the shadow map

- Good, because shadows are kept.
- Bad, because PBR and WBOIT still run.
