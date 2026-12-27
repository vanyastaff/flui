# ADR-0414: Offscreen passes schedule through `RenderGraph`, and 3D scenes cross `DrawOp::Spatial`

- **Status:** Implemented (2026-12-06)
- **Superseded-by:**
  - [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md) for §3 the order of the schedule (declaration order) and the graph a 2D filter builds (one per frame, not one per effect)
  - [ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md) for §3 the 3D scenes only: their passes are planned from what a scene holds, without a graph, and the graph holds no depth and no resolve target
- **Date:** 2026-12-06
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (retained scene damage and bounded closures), [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) (shared `GpuContext` and `FramePainter`), [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md) (`DisplayList` payloads and finiteness at record)
- **Sources:** Yuriy O'Donnell, *FrameGraph: Extensible Rendering Architecture in Frostbite* (GDC 2017); `flutter/flutter` Impeller `entity/contents/filters` and `impeller/scene` (3D-in-2D `EntityPass` targets); Morgan McGuire and Louis Bavoil, *Weighted Blended Order-Independent Transparency* (*JCGT* 2(2), 2013)

## Context and problem statement

Multi-pass GPU effects in `flui-engine` (Dual Kawase blur pyramids, 1D/3D colour LUTs, isolated 2D surfaces, directional shadow maps, MSAA 4x Cook-Torrance PBR viewports and translucent 3D-projected UI cards) allocate temporary attachments whose lifetimes do not overlap across a frame. Imperative pass helpers hardcode `LoadOp`/`StoreOp` choices, retain unreferenced attachments past their last reader, and leave mobile tile-based deferred renderers (`TBDR`) flushing transient MSAA and depth tiles to system DRAM. At the same time, applications embedding 3D meshes (`Scene3d`) or 3D-tilted 2D cards (`CardScene3d`) inside 2D widget trees need deterministic raycasting, damage bounds and recursive surface caps enforced at the `flui-painting` seam before reaching the GPU.

How do `flui-painting`, `flui-layer` and `flui-engine` represent 3D scenes and schedule multi-pass offscreen attachments without warm-frame heap allocations or unbounded recursion?

## Decision drivers

- Zero heap allocations when compiling and materializing a warmed pass graph (`warm_frame_allocations`).
- Declaration-order scheduling over forward RAW and WAW dependencies, dead-pass culling from live outputs, `StoreOp::Discard` after a transient attachment's final touch, and pooled texture aliasing across non-overlapping `[first_pass, last_pass]` lifetimes.
- Seam-enforced recursion and untrusted-asset bounds in `flui-painting` (`SurfacePicture`, `MAX_SURFACE_DEPTH = 8`, `.glb` primitive and vertex budgets) so `flui-layer` and `flui-engine` never disagree on what a scene contains.
- Synchronous, single-device execution inside `FramePainter` with no second GPU context or external 3D engine runtime.

## Considered options

1. **Engine-internal `RenderGraph` DAG + value-typed `flui_painting::scene3d` (`Scene3d`, `CardScene3d`, `SurfacePicture`) crossing `DrawOp::Spatial`.**
2. **Imperative per-feature render-pass encoding over `TexturePool` with no graph compiler.**
3. **Embed an external 3D renderer (`bevy_render` or `rend3`) via external texture handles.**

## Decision

Chosen option: 1, because a small retained-scratch DAG inside `flui-engine` gives Frostbite-style lifetime aliasing, dead-pass culling and TBDR `StoreOp::Discard` across 2D filters with zero warm allocations, while keeping `Scene3d` and `CardScene3d` pure data values in `flui-painting`.

- **§1. `flui_painting::scene3d` owns 3D scene values and raycasting.** `Scene3d` (camera, lights, `Mesh3d` instances with binned SAH `MeshBvh`, `PbrMaterial`, `.glb` parser capped at `MAX_GLB_PRIMITIVES = 1_024`, `MAX_GLB_TOTAL_VERTICES = 1_048_576` and `MAX_NODE_DEPTH = 64`) and `CardScene3d` (`Card3d` projective `Matrix4` quads with optional `WBOIT` and `FragmentShader`) record onto `Canvas` via `draw_scene3d` and `draw_card_scene3d` (`DrawOp::Spatial`). Both expose exact `f64` raycasting (`Scene3d::raycast` -> `SceneHit`, `CardScene3d::raycast` -> `CardHit`) mapping UV hits back into embedded 2D surface coordinates.
- **§2. `SurfacePicture` enforces recursion depth at construction.** `DisplayList::surface_depth` derives nested spatial surface depth from `payloads` without adding fields to `DisplayList`. `SurfacePicture::try_new` refuses any list whose resulting depth exceeds `MAX_SURFACE_DEPTH` (`8`) with `SurfaceDepthError`, so neither `flui-layer` (`SceneContent`) nor `flui-engine` (`scene3d::record`) silently truncates or diverges, and both deduplicate shared `Arc<DisplayList>` pointers per walk.
- **§3. `RenderGraph` compiles and drives offscreen passes.** `crates/flui-engine/src/graph.rs` records `TextureNode`s (transient or imported) and `PassNode`s, builds forward RAW (`writer -> reader`) and WAW (`writer -> writer`) edges in declaration order, rejects any read of a transient texture with no earlier writer (`CompileError::UnwrittenTransient`), culls dead passes backwards from exported roots, assigns `StoreOp::Discard` once a transient texture has no later touch, and aliases non-overlapping transient lifetimes onto shared `TexturePool` slots in `TransientBindings::materialize` using retained scratch vectors. The passes of `Scene3d` and `CardScene3d` are ADR-0542's.

### Consequences

- Good, because transient offscreen textures alias across non-overlapping passes and emit `StoreOp::Discard` for TBDR tile memory without manual lifetime tracking at each call site.
- Good, because `Scene3d` and `CardScene3d` participate in 2D `ClipChain` masks, damage tracking and `DisplayList::fingerprint` like any other `Canvas` command.
- Bad, because `.glb` parsing and PBR shading cover rigid meshes, directional PCF shadows and hemisphere/ambient lighting rather than skeletal skinning or full glTF extensions.

### Confirmation

- `culls_unread_transient_writes`, `rejects_transient_read_without_preceding_writer`, `keeps_declaration_order_between_reader_and_later_overwriter`, and `synthesizes_tbdr_discard_and_aliases_disjoint_transients` (`crates/flui-engine/src/graph.rs`) pin declaration-order graph compilation, dead-pass culling, fail-closed transient reads, and transient aliasing.
- `warm_rect_gradient_text_record_allocates_nothing` and `warm_frame_graph_with_200_transients_allocates_nothing` (`crates/flui-engine/tests/warm_frame_allocations.rs`) pin zero heap allocations across warm `RenderGraph` and `FrameGraph` build, compile and `TransientBindings::materialize`.
- `scene3d_contract` (`crates/flui-painting/tests/scene3d_contract.rs`), `scene3d_readback` (`crates/flui-engine/src/tests/scene3d_readback.rs`) and `card_scene_readback` (`crates/flui-engine/src/tests/card_scene_readback.rs`) pin `.glb` bounds, `SurfaceDepthError`, SAH BVH raycasting, PBR readback, 260-mesh single-frame residency and order-independent `WBOIT`.

## Pros and cons of the options

### 1. Internal `RenderGraph` + `flui_painting::scene3d` over `DrawOp::Spatial`

- Good, because 2D filters, 3D PBR viewports and 2D-in-3D cards share one `wgpu::Device`, one `TexturePool`, one `ClipChain` compositor and one `Scene` damage pipeline.
- Good, because `RenderGraph` and `TransientBindings` reuse capacity across frames with zero warm heap allocations.
- Bad, because `flui-engine` maintains dedicated PBR and `WBOIT` WGSL shaders.

### 2. Imperative pass helpers without a `RenderGraph`

- Good, because no graph compiler is needed for two-pass effects.
- Bad, because load/store ops and transient lifetimes are duplicated by hand across blur pyramids, shadow maps, MSAA resolves and `WBOIT` targets, preventing cross-stage aliasing and `StoreOp::Discard` derivation.

### 3. External 3D engine (`bevy_render` or `rend3`)

- Good, because full game-engine features exist out of the box.
- Bad, because pulling a second ECS/renderer adds tens of megabytes of binary size, breaks `wasm32` / tier boundaries, and cannot interleave 2D `ClipChain` masks or live `DisplayList` textures synchronously inside `FramePainter`.
