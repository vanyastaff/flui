# ADR-0466: A cached path mesh above a size lives on the GPU, and a draw of it uploads only its transform and colour

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (a tessellated draw draws at four samples: kept),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (§1 the cache class, §3 generations checked by a recording: the store is one more holder),
  [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  (a command holds local geometry under an interned transform: kept)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| The path cache keeps untransformed positions and indices of a tessellated fill or stroke | `record/path_cache.rs:252-277`, `record/batches/paths.rs:1108-1111` |
| A cache hit turns every position into a 32-byte `Vertex` with the paint's colour and an unused texture coordinate | `paths.rs:1111-1117`, `record/vertex.rs:40-48` |
| Every vertex is then multiplied by the current affine transform on the CPU and appended to the segment, because `shape.wgsl` has no model matrix | `record/batches.rs:414-438` |
| The segment's vertices are uploaded to the GPU on every frame that draws them | `replay/flush.rs:150-175` |
| WebGL2, a target FLUI ships, has no storage buffer in any stage | `wgpu-types-31.0.1/src/limits.rs:693` (`downlevel_webgl2_defaults`, `max_storage_buffers_per_shader_stage: 0`) |

A 10 000-vertex path (a map outline, a chart series) drawn on every frame of a scroll therefore
costs 10 000 transforms on the CPU and 320 KB of upload per frame, though its shape has not
changed. These are bytes the code names, not a measurement.

The question: where does a cached mesh live, and what does a draw of it upload?

## Decision drivers

- **A hit costs per draw, not per vertex:** a cached mesh drawn again uploads a constant.
- **Draw order and batching stay:** small meshes keep sharing one draw call with their neighbours.
- **Every target, WebGL2 included.**
- **One owner of the bytes:** the store is a holder of ADR-0461's ledger, aged and evicted like the
  other caches.

## Considered options

1. Keep baking every hit on the CPU.
2. Cache the transformed vertices, keyed by the transform too.
3. Keep every cached mesh on the GPU and draw it with a per-instance transform and colour.
4. Option 3 for meshes above a vertex count; smaller ones keep option 1.

## Decision

Chosen option: 4, because the per-vertex bake is the cost of large meshes, while a small mesh baked
into the segment shares its neighbours' draw call, which a mesh of its own cannot.

### §1. The mesh store

`MeshStore`, a holder of the cache class, keeps a cached mesh whose vertex count reaches
`RESIDENT_MESH_VERTICES` in two GPU buffers: positions as `[f32; 2]` (8 bytes a vertex) and `u32`
indices, uploaded once when the mesh is tessellated. Each entry carries the generation of
ADR-0461 §3, and the path cache's entry names it. Below the threshold the cache works as today.
`RESIDENT_MESH_VERTICES` starts at 256 and is set by the measurement of the Confirmation.

### §2. A draw of a resident mesh

A draw whose cache hit names a resident mesh records a `MeshInstance` (the store key and
generation, the affine transform as six `f32`, the colour as four), 40 bytes, into the segment's
instance list, in draw order. The replay draws it with the tessellated route's shape pipeline in
an instanced variant: the positions buffer at vertex slot 0, the instance list at slot 1 with
instance step, so WebGL2 needs no storage buffer. Consecutive instances of one mesh in one
segment are one draw call. A recording that holds a `MeshInstance` checks the generation at splice,
as it does for images (ADR-0461 §3).

### §3. What does not change

The tessellation, the cache key, the four samples of ADR-0454 and the clip of the segment are
those of today. A dashed stroke and a mask-filtered path, which the cache does not hold, are
baked as today.

### Consequences

- Good, because a 10 000-vertex mesh drawn again uploads 40 bytes, not 320 KB, and costs no CPU
  transform.
- Good, because the store's bytes are counted and evicted by the one ledger.
- Bad, because each resident mesh is a draw call of its own: a scene of many large meshes trades
  upload for calls, which the threshold weighs.
- Bad, because the shape pipeline gains an instanced variant: one more pipeline per key that
  draws resident meshes (ADR-0420's lists).

### Confirmation

- A counting test: a 10 000-vertex path drawn on 10 frames under 10 different translations
  uploads its positions once, and each frame's vertex upload for it is 40 bytes.
- A readback test: the path drawn resident and drawn baked read back equal, under a rotation and a
  non-uniform scale.
- A test that an evicted mesh's instance in a cached recording is refused at splice and the chunk
  recorded again (ADR-0461 §3).
- `path_scene` measured before and after at 100, 256, 1 000 and 10 000 vertices a mesh; the
  threshold is the crossover, written into the perf baseline.

## Pros and cons of the options

### 1. Bake every hit

- Good, because it adds nothing.
- Bad, because a large unchanged mesh costs per vertex on every frame.

### 2. Cache transformed vertices

- Good, because a static mesh is uploaded once.
- Bad, because a scroll or an animation changes the transform every frame and misses every time.

### 3. Every mesh resident

- Good, because one rule.
- Bad, because a small mesh becomes a draw call of its own instead of sharing its segment's.

### 4. Resident above a size

- Good, because it removes the per-vertex cost where it is large and keeps batching where it is
  small.
- Bad, because the threshold is one more number to measure and hold.
