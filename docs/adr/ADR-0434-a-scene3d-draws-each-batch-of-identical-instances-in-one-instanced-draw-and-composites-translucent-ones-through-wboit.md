# ADR-0434: A `Scene3d` draws each batch of identical instances in one instanced draw, and composites translucent ones through WBOIT

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Revised:** 2026-12-29: §1, painted batches are drawn from the farthest; §2, the matrices
  of the shadow views lie in the region (ADR-0573); §2 and §3, cards too are instances with kept groups.
  2026-12-30: the count of vertex attributes (ADR-0605).
- **Supersedes:** [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  §3 only (per-instance uniforms at dynamic offsets, a bind group per material created each frame)
- **Superseded-by:** [ADR-0583](ADR-0583-a-material-states-how-its-alpha-is-read-and-a-cut-out-settles-its-depth-before-it-is-shaded.md)
  for §1 (what sets batches apart, the order of the opaque pass) and §4 (which materials are
  translucent) only
- **Related:** [ADR-0414](ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md)
  (3D scenes as commands of a canvas), [ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md)
  (the passes of a scene and their targets), [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (the 3D pipelines are one entry of the prebuilt set), [ADR-0404](ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md)
  (WebGL2 behind `webgl2`)
- **Sources:** Bevy 0.16 release notes, "GPU-Driven Rendering" (mesh input uniforms in a storage
  buffer, compute culling, `multi_draw_indexed_indirect`), <https://bevy.org/news/bevy-0-16/>;
  Filament `RenderableManager::Builder::instances` and `InstanceBuffer`
  (<https://google.github.io/filament/>); three.js `InstancedMesh` (per-instance matrices as an
  `InstancedBufferAttribute`) and `BatchedMesh` (`WEBGL_multi_draw`, matrices in a data texture),
  <https://threejs.org/docs/>; wgpu 30 `RenderPass::multi_draw_indexed_indirect`, which needs
  `DownlevelFlags::INDIRECT_EXECUTION` (absent on WebGL2); W3C WebGPU §3.6 limits
  (`maxVertexAttributes` 16, `maxStorageBuffersPerShaderStage` 8, none in the vertex stage on
  WebGL2); McGuire and Bavoil, "Weighted Blended Order-Independent Transparency", JCGT 2(2), 2013

## Context and problem statement

After ADR-0432 a `Scene3d` of 1 000 copies of one cube draws 2 000 calls (one shadow and one PBR
`draw_indexed(.., 0..1)` per instance), sets a dynamic offset per draw and creates three bind
groups every frame (shadow, scene, material), all over the per-frame uniform ring, which moves.
Translucent instances are sorted back to front on the CPU and blended over, so two translucent
meshes that interpenetrate show the order of their centres, not of their pixels; `CardScene3d`
already composites translucent cards order-independently. The targets are 1 000
identical meshes in one draw per pass, no bind group created on a warm frame, no allocation per
frame, and translucent meshes through the cards' WBOIT. How does a scene hand per-instance data to
the GPU on every backend FLUI supports, WebGL2 included?

## Decision drivers

- Every target draws the same result: WebGPU, Vulkan, Metal, DX12 and WebGL2 behind `webgl2`
  (`platform-support.toml`). WebGL2 has no storage buffers and no indirect draws.
- A warm frame of an unchanged scene creates no bind group and allocates nothing per instance;
  the recording handed to the encode worker (ADR-0432 §1) still creates nothing.
- Draw count tracks distinct `(mesh, material)` pairs, not instances.
- The translucent result does not depend on instance order, and reuses the WBOIT targets and
  resolve pipeline `CardScene3d` has.
- The prebuilt pipeline set (ADR-0456) does not grow for this.

## Considered options

1. Keep a uniform per instance at a dynamic offset, one draw per instance (ADR-0432 §3).
2. A per-instance vertex buffer (`VertexStepMode::Instance`) holding each instance's matrices and
   factors; one `draw_indexed` per batch (Filament, three.js `InstancedMesh`).
3. A storage buffer of instance records indexed by `@builtin(instance_index)` (Bevy's mesh input
   buffer).
4. GPU-driven: a compute pass culls instances and writes indirect arguments, drawn with
   `multi_draw_indexed_indirect` (Bevy 0.16, three.js `BatchedMesh`).
5. For translucency: keep the CPU sort; WBOIT; or per-pixel lists or depth peeling.

## Decision

Chosen: option 2 for instances, WBOIT for translucency.

### §1 Batches

`InstanceBatcher` (`scene3d/batches.rs`) groups a scene's instances by
`BatchKey { mesh, kind, material, double_sided }`, the derived order putting a mesh's
batches side by side. Each batch is one `draw_indexed(0..index_count, 0, 0..n)` in its pass; the
shadow pass, which reads the model matrix alone, draws each mesh once over the run of its batches but
those of cut-outs (ADR-0583 §3).
The instance buffer is bound from the batch's first record, so every draw's instance range starts
at zero and no backend needs `first_instance`.

The opaque pass draws the solid batches first, the cut-outs, then the painted ones from the
farthest: a painted material writes depth where its texture covers a pixel in part (a soft edge of a
live surface or of an image), and what is behind has to be there by then. The instances of such
a batch lie from the farthest as well. The distance of an instance is that of its mesh's middle along the
camera's sight, and that of a batch is its farthest. Meshes are ordered as wholes, so an order that
differs from pixel to pixel, as of two that cross or of a small one over the far part of a large one, and
two batches whose instances interleave, are not right at every pixel. A translucent instance behind a
partly covered pixel does not show there: its pass comes after the opaque one and tests that depth.

### §2 One region per scene in a persistent frame buffer

```rust
#[repr(C)] struct MeshInstance { model: [f32; 16], normal_col0..2: [f32; 4],
    base_color: [f32; 4], pbr_params: [f32; 4], emissive: [f32; 4] } // 160 bytes, locations 4..=13
pub(super) struct FrameData { buffer: Option<wgpu::Buffer>, capacity: u64, cursor: u64 }
impl FrameData { fn write(&mut self, &Device, &Queue, bytes: &[u8]) -> Region }
```

A scene writes `Scene3dUniforms`, the matrix of each view its lights cast shadows from (256 bytes
apart, ADR-0573), then its `MeshInstance`s in batch order,
with one `queue.write_buffer` into a `VERTEX | UNIFORM | COPY_DST` buffer that persists across
frames; its cursor rewinds after the frame's final submit. The scene uniforms bind at a dynamic
offset, as each matrix does in the shadow pass, the instances as vertex buffer 1. A region
that does not fit replaces the buffer with one large enough for the frame so far; instances past
the device's buffer limit (at most `u32::MAX` bytes) are not drawn. A `CardScene3d` writes a region for each of
its passes, one `CardInstance` per card: neighbours that show one picture and have as many sides draw in one
call (`scene3d/card_batches.rs`).

### §3 Bind groups kept across frames

`BindGroupCache` (`scene3d/bindings.rs`) creates each group on the replaying thread the first time
its resources meet and reuses it while they stay the same: the shadow group keyed by the frame
buffer, the scene group by the buffer and shadow view, a material group by its three views, a card group by
its picture, the WBOIT resolve group by its two views. Material and card groups unused for 60 frames go, and every group a
frame did not bind goes once more than 256 remain. The scene and resolve groups go with the shadow
map and WBOIT targets they name when those are evicted as idle, and the groups over a replaced
frame buffer go at the next scene, so no kept group holds an evicted attachment or a replaced
buffer alive. The recording receives clones and creates none.

### §4 Translucent instances through WBOIT

An instance whose material is translucent (ADR-0583 §1) joins a translucent batch.
After the opaque pass, a WBOIT accumulation pass draws those batches with the PBR shader's
`fs_wboit` into two targets, testing the opaque depth without writing it, with the weight
`CardScene3d` uses: `Rgba16Float` holds the summed weighted colour and, in alpha, the share of
what is behind that still shows; `R16Float` holds the summed weights. Both blend alike (colour
adds, alpha multiplies by one minus the source's), since GLES 3.0 and WebGL2 have one blend state
for all of a pass's targets. The cards' resolve pipeline composites them over the resolved colour.
A multisampled scene accumulates at 4x and resolves the
two targets; where those formats cannot multisample, a scene with translucent instances draws at
1x. One set of pipelines per sample count (opaque, culled or not, and translucent) replaces the blend pipelines, one for one.

### Consequences

- Good, because 1 000 identical cubes draw 2 calls instead of 2 000, and a warm frame creates 0
  bind groups instead of 3 (`a_thousand_identical_meshes_draw_once_per_pass_from_kept_bind_groups`).
- Good, because the heavy hybrid frame of ADR-0432 encodes in 6.2 ms in place on lavapipe, from
  7.1 to 7.3 ms (`a_heavy_hybrid_frames_encode_time_with_and_without_the_worker`).
- Good, because translucent meshes no longer depend on instance order, and the sort and its
  scratch are gone.
- Bad, because WBOIT approximates: surfaces of very different depth or alpha differ from what an
  exact back-to-front blend draws, and the weight is tuned for `[0, 1]` depth.
- Bad, because a material group holds its textures alive until it goes idle or the cache sheds it.
- Neutral, because the PBR pipeline uses 15 of the 16 vertex attributes every backend guarantees, one of them
  the colour of ADR-0605;
  per-instance data beyond these ten vectors needs option 3, behind a WebGL2 fallback.

### Confirmation

- `scene3d_instancing::a_thousand_identical_meshes_draw_once_per_pass_from_kept_bind_groups`
  (`crates/flui-engine/tests/scene3d_instancing.rs`).
- `warm_frame_allocations::a_warm_instanced_scene3d_encode_allocates_what_one_instance_allocates`.
- `scene3d_readback::a_thousand_instances_of_one_mesh_draw_what_a_thousand_meshes_draw` and
  `scene3d_readback::translucent_meshes_composite_through_wboit_whatever_their_order`, at 1x and
  4x.
- `soft_surface_readback::a_soft_surface_shows_the_face_behind_it`.
- `scene3d::batches::tests::interleaved_instances_are_placed_contiguous_per_batch_and_mesh`,
  `scene3d::resources::tests::a_dropped_shadow_atlas_or_wboit_target_drops_the_groups_over_it`
  and `scene3d::resources::tests::a_replaced_frame_buffer_drops_the_groups_over_it`.

## Pros and cons of the options

### 1. A uniform per instance

- Good, because it needs no instance layout.
- Bad, because draws, offsets and the per-frame ring's bind groups scale with instances.

### 2. A per-instance vertex buffer

- Good, because every backend has instanced vertex attributes, WebGL2's `vertexAttribDivisor`
  included, and the data costs no bind group.
- Bad, because the record is capped by the vertex attribute limit and is read in the vertex stage
  only, so the fragment stage gets it through flat varyings.

### 3. A storage buffer indexed by `instance_index`

- Good, because a record can be any size and any stage can read it.
- Bad, because WebGL2 has no storage buffers, so it needs a second path (Bevy falls back to
  uniform arrays in batches), and the buffer needs a bind group of its own.

### 4. GPU-driven multi-draw-indirect

- Good, because distinct meshes in one buffer draw in one call and culling moves to the GPU, the
  current best result for scenes of thousands of distinct meshes.
- Bad, because WebGL2 has no indirect draws and WebGPU has no multi-draw-indirect in its core, so
  every web target needs the CPU path anyway; FLUI's scenes are tens to thousands of copies of a
  few meshes, where option 2 already reaches one draw per mesh. It is the next step once a scene
  of many distinct meshes is measured.

### 5. Translucency

- The CPU sort is exact only for convex, non-intersecting meshes and costs a sort per frame.
- WBOIT is order-independent in one pass with two targets and is already built for cards.
- Per-pixel lists need storage buffers and atomics (not on WebGL2); depth peeling needs a pass per
  layer.

## More information

Revisit option 4 when a measured scene draws more than a few hundred distinct meshes, or when
multi-draw-indirect reaches WebGPU core.
