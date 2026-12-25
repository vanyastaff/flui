# ADR-0466: A cached path mesh above a size lives on the GPU, and a draw of it uploads only its transform and colour

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Revised:** 2026-12-24 (§1: a resident mesh is a pair of spans in pages shared by all of them, where
  it had two buffers of its own; a frame drawn from triangles by ADR-0515 keeps smaller meshes there
  too, as its §2 says)
- **Related:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (a tessellated draw draws at four samples: kept),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (§1 the cache class and §3 the generations a recording checks: the path cache's entry, already a
  cache-class holder, gains a GPU half)

## Context and problem statement

At `origin/main`:

| Fact | Evidence |
|---|---|
| The path cache keeps untransformed positions and `u32` indices of a tessellated fill or stroke, keyed by its commands, paint and a scale bucket | `record/path_cache.rs:285-315`, `record/batches/paths.rs:1076-1116` |
| A cache hit turns every position into a 32-byte `Vertex` with the paint's colour and an unused texture coordinate | `record/batches/paths.rs:1082-1086`, `record/vertex.rs:40-48` |
| Every vertex is then multiplied by the current affine transform on the CPU and appended to the segment, because `shape.wgsl` has no model matrix | `record/batches.rs:438-463` |
| The replay writes the segment's vertices into a pooled buffer on every frame that draws it | `replay/flush.rs:282-307`, `resources/buffer_pool.rs:170-262` |
| Instanced pipelines already draw with a first-instance range from a vertex buffer stepped per instance | `replay/flush.rs:690,1017` |
| WebGL2 has no storage buffer in any stage | `wgpu-types-31.0.1/src/limits.rs:693` (`downlevel_webgl2_defaults`) |

A 10 000-vertex path (a map outline, a chart series) drawn on every frame of a scroll therefore
costs 10 000 transforms on the CPU and 320 KB written per frame, though its shape has not changed.
These are bytes the code names, not a measurement.

The question: where does a cached mesh live, and what does a draw of it write?

## Decision drivers

- **A hit costs per draw, not per vertex,** for the meshes where the vertex count dominates.
- **Small meshes keep batching:** a small mesh baked into its segment shares one draw call with
  its neighbours.
- **One owner per mesh:** the bytes, the generation and the age of a mesh belong to one entry.
- **Every target, WebGL2 included.**

## Considered options

1. Keep baking every hit on the CPU.
2. Cache the transformed vertices, keyed by the transform too.
3. A per-vertex transform index into a table of the frame's transforms.
4. Keep the mesh of a path cache entry on the GPU once it is hit again, above a vertex count, and
   draw it with a per-instance transform and colour.

## Decision

Chosen option: 4, because it removes the per-vertex work where it is large, keeps one owner, and
leaves small meshes in their segments. Option 3 keeps batching without a threshold but still writes
every vertex every frame, since each vertex carries its draw's index; option 2 misses on every
frame of a scroll.

### §1. The entry owns its GPU half

A `CachedPath` (`record/path_cache.rs:162-177`) holds, beside its positions and indices,
`gpu: Option<MeshPlacement>`, two spans of the cache's `MeshPages` (`record/path_cache/mesh_pages.rs`):

```rust
struct MeshPlacement {
    positions: Span, // [f32; 2] per vertex, 8 bytes
    indices: Span,   // u32, counted from the start of the page of positions
}
```

A page is one buffer that many meshes share, of the shelves that hold the tiles too
(`record/gpu_pages.rs`, ADR-0512): 32 KiB at first, doubled for each page made while others are in
use, up to 4 MiB, and as large as its mesh for one that needs more, up to 32 MiB. It is never moved,
and goes when nothing is placed in it. Draws of meshes that lie in one pair of pages bind it once.
Indices count from the start of the page because WebGL2 has no draw with a base vertex.

An entry becomes resident when it is hit on two consecutive ticks (ADR-0461 §2) and its vertex
count reaches `RESIDENT_MESH_VERTICES`, so a mesh drawn once, or re-tessellated by a scale that
crosses a bucket every frame, never is. Recording is device-free: it marks the entry wanted, with
the box of its positions, and the painter, once the frame is recorded, places what is wanted, makes
the pages that are new and writes each mesh once (`PathCache::prepare_resident_meshes`). A mesh the
ledger has no page for, or one larger than a page may be, is drawn baked. Each `ResidentMeshBatch`
carries that box, so what sizes a layer's target or bounds a pass (ADR-0482) reads a resident draw
from the recording alone, before any buffer exists. The ledger counts the CPU half by its entry and
the pages whole, and evicting the entry gives its spans back; a hit marks the entry used at the
current tick when it is recorded and when a cached recording that names it is spliced.

### §2. A draw of a resident mesh

A hit on a resident entry records a `ResidentMeshDraw` (the entry's key and generation, the affine
transform as six `f32`, the colour as four `f32`), 40 bytes, into the segment's instance list in
draw order. The replay draws it with an instanced variant of the shape pipeline: the positions at
vertex slot 0, the instance list at slot 1 stepped per instance, as the existing instanced
pipelines draw. Consecutive draws of one entry in one segment are one draw call. A cached recording
that holds a `ResidentMeshDraw` checks the generation at splice and records the chunk again on a
mismatch, as for images (ADR-0461 §3).

### §3. Threshold and counter

`RESIDENT_MESH_VERTICES` starts at 256 and is set by a perf scenario, `resident_path_mesh`, in the
engine perf target `crates/flui-engine/tests/perf.rs`, at 100, 256, 1 000 and 10 000 vertices a
mesh, held by `flui_testing::perf::Baselines` (ADR-0396). `GpuWork`
gains `uploaded_bytes`, the bytes the frame writes to buffers.

### Consequences

- Good, because a 10 000-vertex mesh drawn again writes 40 bytes, not 320 KB, and costs no CPU
  transform.
- Good, because one entry owns a mesh's bytes, generation and age.
- Bad, because each resident mesh is a draw call of its own.
- Bad, because a page stays whole while one mesh lies in it: the first pair is 64 KiB for one small
  mesh.
- Bad, because the shape pipeline gains an instanced variant (ADR-0456's lists).

### Confirmation

- `meshes_share_their_pages` (`src/record/path_cache.rs`): two meshes lie in one pair of pages, the
  indices of the second count from where its positions start, and the pages go with the last of them.
- `a_refused_mesh_takes_no_other_with_it`: a mesh there is no room for leaves the room to the others.
- A counting test: a 10 000-vertex path drawn on 10 frames under 10 translations writes its
  positions once, on the second frame, and each later frame's `uploaded_bytes` for it is 40.
- A readback test: the path drawn resident and drawn baked read back equal under a rotation and a
  non-uniform scale.
- A test that an evicted entry's draw in a cached recording is refused at splice and the chunk
  recorded again, and that a mesh re-tessellated every frame by a crossing scale stays baked.
- The perf scenario `resident_path_mesh` holds its counts in its baseline.
- The instanced variant on WebGL2 and GLES is a row of `crates/flui-native/platform-parity.toml`,
  owed a run.

## Pros and cons of the options

### 1. Bake every hit

- Good, because it adds nothing.
- Bad, because a large unchanged mesh costs per vertex on every frame.

### 2. Cache transformed vertices

- Good, because a static mesh is written once.
- Bad, because a scroll or an animation changes the transform every frame and misses every time.

### 3. Per-vertex transform index

- Good, because small and large meshes batch together without a threshold.
- Bad, because the index is per draw, so every vertex is written again every frame.

### 4. Resident above a size

- Good, because it removes the per-vertex work where it is large and keeps batching where it is
  small.
- Bad, because the threshold is one more number to measure and hold.
