# ADR-0432: A frame's 3D scenes record on an encode worker, and bind one group per material

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Revised:** 2026-12-25: §1 plans the passes of a scene where it compiled a graph for it
  ([ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md) §1)
- **Superseded-by:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  for §3 only (instances in a per-instance vertex buffer, bind groups kept across frames)
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the raster executor that drives the painter), [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (what crosses a thread), [ADR-0414](ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md)
  (3D scenes as commands of a canvas), [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (the frame graph and its declaration-order schedule)
- **Sources:** wgpu 30 `CommandEncoder::finish` (wgpu-core `command/mod.rs`, `encode_commands`:
  validation, barriers and HAL encoding run in `finish`, on the calling thread);
  wgpu-hal 30 `vulkan/device.rs` (`create_bind_group` locks the device's descriptor allocator);
  Bevy 0.18 [`RenderContext::add_command_buffer_generation_task`](https://docs.rs/bevy_render/0.18.1/bevy_render/renderer/struct.RenderContext.html)
  (tasks record `CommandBuffer`s in
  parallel on the compute task pool, submitted in graph order); Vulkan secondary command
  buffers (`VK_COMMAND_BUFFER_LEVEL_SECONDARY`, recorded on other threads, executed from a primary);
  Metal `MTLParallelRenderCommandEncoder`; WebGPU `GPURenderBundle` (W3C WebGPU)

## Context and problem statement

A `Scene3d` replays inline inside the 2D walk: it rasterizes its live surfaces, compiles its
graph, writes a uniform per instance through `queue.write_buffer`, creates a bind group per
instance and pass, encodes its shadow and PBR passes into the frame's one encoder, and the walk
composites the result. On lavapipe a frame of 600 shadowed meshes, 4096 rectangles and 16
translucent cards spent 25 to 26 ms of CPU in its encode, most of it in the 1 200 bind groups
and the 1 201 queue writes. The target is that the scene's passes record into a
separate encoder in parallel with the 2D pass and that both go in one submission, in graph order,
cutting the CPU encode of such a frame by 30 to 40% on four or more cores.

How does a scene's encode leave the replaying thread without breaking the frame's order, its
zero-allocation recording, or ADR-0323's rule that a job owns what it reads?

## Decision drivers

- Graph order holds whatever thread records: a pass that reads a texture runs after the pass that
  wrote it, within one `queue.submit`.
- Nothing the painter owns is shared with another thread: no lock on painter state, no
  `unsafe impl Send` (ADR-0323 §3), no `async` on the frame path.
- The CPU cost removed must be the expensive part. In wgpu 30 that is `finish` and resource
  creation, not the `set_*` and `draw` calls, which only append to a list.
- A warm frame's recording allocates nothing (`warm_frame_allocations`), and the replay keeps its
  scratch across frames.
- wasm32, a machine of one core, and a refused thread record in place with the same result.

## Considered options

1. Keep recording in place in the frame's one encoder.
2. Record each top-level scene on a worker thread into its own command buffer, placed by a split
   of the frame's encoder; the scene plans its own passes (Bevy's parallel node recording).
3. Move the scene onto the frame graph first and record every graph pass on a pool of threads.
4. Record the scene's opaque draws into a `RenderBundle` once and replay it each frame (WebGPU
   render bundles; Metal's indirect command buffers).
5. Vulkan secondary command buffers or a Metal parallel render encoder: several threads record
   one render pass.

## Decision

Chosen option: 2, with the bind group cost removed from the recording itself.

### §1 The frame's buffers

`FrameEncoder` holds an ordered list of finished buffers (`FrameCommands`, at most four inline).
`split` finishes what has been recorded and continues in a fresh encoder; `insert` places a
buffer at a position a split returned. Before the walk, `GpuReplay::prepare_scenes_ahead`
prepares each top-level `Scene3d` on the replaying thread (live surfaces rasterized, passes
planned, meshes resident, uniforms written, attachments taken, timestamp slots taken) into a
`Scene3dRecording` of owned handle clones and dispatches it. Then it splits. After the walk,
`join_scenes_ahead` splits again, so the walk's own `finish` runs while the worker still records,
and inserts each scene's buffer after the first split, in draw order. A frame with one scene
submits `[opening and live surfaces, scene, walk, tail]`. Scenes inside a layer, a filter or a
surface record in place, as do scenes no worker takes.

```rust
pub(crate) trait SideRecording: Send + 'static {
    fn record(&mut self, device: &wgpu::Device, encoder: &mut FrameEncoder);
}
pub(crate) struct EncodeWorker<J: SideRecording> { /* tickets, in-flight count, thread */ }
impl<J: SideRecording> EncodeWorker<J> {
    pub(crate) fn dispatch(&mut self, device: &wgpu::Device, recording: J) -> Result<Ticket, J>;
    pub(crate) fn join(&mut self, ticket: Ticket) -> Result<Recorded<J>, CaughtPanic>;
}
```

The worker (`frame/encode_worker.rs`) starts on a painter's first dispatch, on a machine of more
than one core, and is joined when the painter drops. At most `CAPACITY` (8) recordings are in
flight. Each answer carries its ticket; answers a frame that unwound never joined are discarded
when the next frame dispatches. A recording that panicked is caught on the worker and resumed on
the replaying thread once the frame's other recordings are placed.

### §2 What stays held

A prepared scene's live surfaces stay out of the layer pool until the split (`held_live`), since
every buffer after it runs after the recordings that sample them; a scene recorded in place
releases only the surfaces it added. Its resolved texture stays with the replay until the walk
composites it. The shadow map and the depth and MSAA attachments are shared by every scene of the
frame; their buffers run one after another and each pass clears what it writes first.

### §3 One bind group per material

The shadow uniforms and the instance uniforms of a scene are each written as one run
(`push_run_element`, one `queue.write_buffer`), and the per-instance binding has a dynamic offset.
The shadow pass binds one group for all instances; the PBR pass binds one group per distinct
triple of material views. `GpuWork` counts are unchanged: each draw still sets its group.

### Consequences

- Good, because the hybrid frame's encode fell from 25 to 26 ms to 7.1 to 7.3 ms on lavapipe
  (four cores), measured by `a_heavy_hybrid_frames_encode_time_with_and_without_the_worker`;
  the cut comes from §3.
- Neutral, because with §3 in place the worker moved the same frame between 94% and 110% of the
  in-place time on lavapipe: the scene's recording is about 1 ms and the 2D walk dominates. The
  30 to 40% target is owed to a run on a hardware driver ([gaps](../gaps.md)).
- Bad, because before §3 the worker made the frame slower (140% to 154%): wgpu-hal's descriptor
  allocator and lavapipe's descriptor path serialize bind group creation, so a worker that creates
  bind groups while the walk does contends instead of overlapping. A recording handed to the worker
  creates a handful of bind groups at most.
- Bad, because `CardScene3d` still records in place, and no static batch is a `RenderBundle`
  ([gaps](../gaps.md)).

### Confirmation

- `parallel_encoding::top_level_scenes_record_on_the_worker_and_draw_what_one_encoder_draws`
  (`crates/flui-engine/tests/parallel_encoding.rs`): two scenes with live surfaces of one size
  record on the worker into five buffers and draw the bytes the in-place frame draws; releasing
  the surfaces before the split, or inserting after the walk's buffer, fails it.
- `parallel_encoding::a_frame_without_a_scene_records_into_one_buffer`.
- `scene3d_readback` and `card_scene_readback` read the shaded pixels through the dynamic offsets,
  and `warm_frame_allocations` keeps a warm scene's recording at zero allocations.

## Pros and cons of the options

### 1. In place

- Good, because nothing crosses a thread.
- Bad, because a scene's `finish` work and resource creation stay on the replaying thread.

### 2. A worker per painter, buffers placed by splits

- Good, because order is the submission's, which the GPU guarantees, and the scene's own graph
  keeps its culling and `StoreOp` synthesis unchanged.
- Good, because a job owns clones of `Send + Sync` handles (ADR-0323 §2 `job`, `worker-result`).
- Bad, because a frame with scenes submits up to four buffers instead of one.

### 3. Frame graph first, then a pool

- Good, because every graph pass could record in parallel and the scene's transients would alias
  with the frame's.
- Bad, because replay's draw-order walk is one sequential encoder (ADR-0429 §3), the workspace
  has no pool, and the gain needs per-pass encoders the walk does not have; the move onto the
  frame graph stays a gap of ADR-0429.

### 4. Render bundles

- Good, because a static scene's draws would be recorded once.
- Bad, because a bundle bakes its bind groups and buffers, and the scene's uniforms move in the
  ring every frame; it needs persistent per-scene uniform storage first.

### 5. Secondary command buffers, parallel render encoders

- Good, because one large pass can record on several threads.
- Bad, because wgpu exposes neither, and the frame's passes are many and small, so splitting
  across passes is where the parallelism is.
