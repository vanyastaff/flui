# ADR-0429: A frame's image filters and path shadows lower onto one render graph before replay

- **Status:** Accepted (owner-approved roadmap step P1.3, 2026-12-10)
- **Date:** 2026-12-10
- **Supersedes:** [ADR-0414](ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md)
  §3 for the order of the schedule and for where a 2D filter builds its graph;
  [ADR-0428](ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md)
  §2 for the graph a path shadow's passes join and for the tile, now a transient
- **Related:** [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)
  (no pipeline is built on a warm frame; the lowering builds none)
- **Sources:** Yuriy O'Donnell, *FrameGraph: Extensible Rendering Architecture in Frostbite*
  (GDC 2017); Hans-Kristian Arntzen, [*Render graphs and Vulkan, a deep
  dive*](https://themaister.net/blog/2017/08/15/render-graphs-and-vulkan-a-deep-dive/) (Granite,
  2017); [Filament's FrameGraph notes](https://google.github.io/filament/notes/framegraph.html);
  `bevy_render` 0.18
  [`render_graph`](https://docs.rs/crate/bevy_render/0.18.1/source/src/render_graph/graph.rs) and
  its `TextureCache`; [`zenfg`](https://docs.rs/zenfg), a wgpu frame graph with transient aliasing;
  `vello_encoding` 0.8
  [`resolve.rs`](https://docs.rs/crate/vello_encoding/0.8.0/source/src/resolve.rs); `wgpu-types`
  30.0.1 `TextureUsages::TRANSIENT_ATTACHMENT`; Chromium, *Intent to Ship: WebGPU: Transient
  attachments*

## Context and problem statement

ADR-0414 gave `flui-engine` a `RenderGraph` that culls, folds clears, synthesizes `StoreOp` and
aliases transients. Its users each built a graph of their own: every blur ran a two-pass or Kawase
graph inside `apply_blur`, every path shadow a three-pass graph, and the other filter stages
(dilation, erosion, colour matrix, LUT, resample) took textures from the layer pool by hand. A
graph that sees one blur cannot alias that blur's intermediates with the next stage's, so a chain
of input, blur, dilation and colour matrix held three textures of its size at its peak (the input,
the stage's intermediate and its output), and each stage chose its `LoadOp`/`StoreOp` itself.

How does a frame's offscreen work reach one graph that sees every intermediate, without a warm-frame
allocation and without moving replay's draw-order walk?

## Decision drivers

- Aliasing across stages and filters: the peak of a chain, and of a frame of chains, is what the
  compiler can prove live at once, not what each helper held.
- Every attachment's load and store from the one compiler: a write is stored only for a later
  reader, an MSAA target resolved in its pass and a depth target are discarded.
- Zero heap allocations on a warm frame for lowering, compiling and materializing
  (`warm_frame_allocations`).
- Replay stays a synchronous walk of `draw_order` (ADR-0414 §3); the graph decides targets and
  operations, not the order commands are encoded.
- A kind moves wholly: once its passes are on the frame graph, no pool path for it stays.

## Considered options

1. Keep a graph per effect (ADR-0414 §3 as built).
2. Lower the recorded frame onto one graph before replay, schedule in declaration order, and let
   replay encode each pass into the target the graph bound (Frostbite, Granite, Filament).
3. Build the graph during replay with deferred execute closures (Frostbite's setup and execute
   lambdas, Bevy's node graph).
4. Avoid offscreen textures: a resolver packs the frame for a fixed compute pipeline (Vello).
5. Option 2 with memoryless attachments: an MSAA or depth transient the compiler proves cleared,
   never read and discarded takes `TextureUsages::TRANSIENT_ATTACHMENT`.

## Decision

Chosen option: 2, because it is the only one whose compiler sees every intermediate of a frame
while replay keeps its walk and its zero-allocation warm path; option 5 builds on it and is left
for the MSAA and depth passes still off the graph.

### §1 Lowering

`FrameGraph` (`graph/frame.rs`), owned by `GpuResources`, lowers `draw_order` once per submit,
before replay. `FrameGraphBuilder::items` walks every `DrawItem` with no wildcard arm, carrying a
`LowerContext { origin, size, attachment }`: the frame's imported attachment at the root, a
filter's input transient inside its `items`, the live surface of a `DrawOp::Spatial`. Each lowered
stage gets a `StageId`, written into `FilterOp::stage` and `PathShadowOp::stage`, and a
`StagePlan`:

| Stage | Passes declared | Last pass |
|---|---|---|
| Filter | the input (`Render2d`, clears), one `Filter` pass per target of each `ImageFilterPass` (`blur_target_sizes` for a blur, two for a morphology, one for a matrix, LUT or resample) | `Composite` reading the last target, writing the context's attachment |
| Path shadow | the `R8Unorm` mask (`Render2d`), the blur across (`Filter`, `R8Unorm`), the blur down (`Filter`, frame format) | `Composite` reading the tile, writing the context's attachment |

A stage that writes its context keeps its nested inputs live and orders them before their reader.
A filter whose frame is empty or above `max_texture_dimension_2d` declares nothing, since replay's
admission refuses it before it reads a stage.

```rust
pub(crate) struct FrameGraph {
    graph: RenderGraph,
    bindings: TransientBindings,
    plans: Vec<StagePlan>,
    steps: Vec<Step>,          // Step { pass: PassId, texture: TextureHandle }
    chain: Vec<Range<u32>>,
    pass_slots: Vec<u32>,
    // format, max_extent
}
impl FrameGraph {
    pub(crate) fn lower(&mut self, items: &mut [DrawItem], origin: AttachmentOrigin,
        size: (u32, u32), format: TextureFormat, max_extent: u32,
        pool: &mut TexturePool) -> Result<(), CompileError>;
    pub(crate) fn target(&self, step: Step) -> PassTarget; // { view, texture, ops }
}
```

### §2 Schedule

Edges are built from each texture's last earlier writer and readers, so they all point forward,
and the compiled schedule is the declaration order with dead passes removed. Liveness intervals
and first-fit aliasing (exact descriptor) run in that order, which is the order replay encodes.
The one cycle left, a pass that reads a texture it writes, is still `CompileError::CycleDetected`.

### §3 Replay

`GpuReplay::replay_filter` and `render_path_shadow` read their plan by `StageId` and encode each
pass into `FrameGraph::target`, whose `ops` come from the compiler. The encoders (`apply_blur`,
`apply_morphology`, `apply_color_matrix`, `apply_lut`, `apply_resample`) take a source view and
`PassTarget`s and acquire nothing. A path shadow whose replayed frame differs from the lowered one
is a `BUG:` assertion. `release_frame_graph` returns the slots to the pool after the frame's
snapshots.

### Consequences

- Good, because a chain of input, Gaussian blur, dilation and colour matrix declares six textures
  of one size and binds two (17 672 of 53 016 bytes at 47 by 47 texels), against three live on the
  pool path; a second such chain in the frame binds nothing more.
- Good, because no filter or shadow stage chooses a load or a store: every transient's first write
  clears and a write nothing reads later is discarded.
- Good, because `PassKind::Copy`, which no production pass declared, left the graph.
- Bad, because packing matches exact descriptors: chains of different sizes in one frame share no
  slot (a frame of two chains and a filtered path shadow binds 214 234 of 376 578 bytes).
- Bad, because backdrop filters, layer offscreens, clip masks, SSAA and the 3D scenes still take
  pool textures or graphs of their own ([gaps](../gaps.md)).

### Confirmation

- `painter::tests::frame_graph::a_frame_lowers_every_filter_and_shadow_onto_one_aliased_graph`:
  three filters and a nested path shadow lower onto one graph; two sibling chains of one size bind
  the same slots, and the shadow's passes stay inside its filter's input interval, compositing into
  that input.
- `painter::tests::frame_graph::whole_frame_aliasing_binds_a_third_of_a_chains_declared_bytes`:
  the numbers above.
- `painter::tests::frame_graph::an_intermediate_is_stored_only_for_a_later_reader`: every
  transient write stores if and only if a later pass reads it, and its first write clears.
- `graph::tests::synthesizes_tbdr_discard_and_aliases_disjoint_transients`: an MSAA target
  resolved in its pass and a depth target are discarded.
- `warm_frame_allocations` drives `testing::measure_warm_render_graph` through `FrameGraph::begin`,
  a nested path shadow, a three-stage chain and `finish`: no allocation.
- `tests::path_shadow_readback` and the filter readback suites read the moved encoders' pixels.

## Pros and cons of the options

### 1. A graph per effect

- Good, because each helper is self-contained.
- Bad, because no graph sees two stages, so nothing aliases across them, and the stages outside a
  graph pick their own load and store.

### 2. One frame graph lowered before replay

- Good, because the compiler sees the frame's intermediates and replay's walk is unchanged.
- Good, because the graph's capacities, plans and steps are retained, so a warm frame allocates
  nothing; Filament rebuilds its graph every frame the same way.
- Bad, because the lowering repeats the walker's structure, and its frame for a stage must match
  replay's (held by an assertion for a path shadow).

### 3. Deferred execute closures

- Good, because declaration and encoding sit in one place, as in Frostbite and Bevy.
- Bad, because a boxed closure per pass allocates each frame, and replay's draw-order walk would
  have to be rebuilt as closures over borrowed resources.

### 4. A resolver and a fixed compute pipeline

- Good, because Vello resolves late-bound resources into one packed encoding and spills its blend
  stack to memory, with no intermediate texture to schedule.
- Bad, because a blur, a morphology or a backdrop samples a neighbourhood of an offscreen image;
  Vello has no such filter, and FLUI's raster pipelines would be replaced.

### 5. Memoryless attachments

- Good, because on tile-based GPUs a `TRANSIENT_ATTACHMENT` texture never reaches memory, which
  the compiler can prove for a discarded MSAA or depth target.
- Neutral, because it needs those targets on the graph first (the 3D scenes, SSAA, clip masks).

## More information

The pool path's high-water mark for a stage was the input, the stage's intermediate and its output;
the frame graph binds two textures for the whole chain. Aliasing textures of different sizes onto
one allocation (size classes, or heaps with placed resources) is not available through wgpu and is
listed in [gaps](../gaps.md).
