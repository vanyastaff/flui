# ADR-0481: A stroke whose blend is not idempotent tests and writes a monotonic per-draw depth step in its pass

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-20
- **Revised:** 2026-12-24: §4 names the warm-up's list of ADR-0513 in place of a set's deferred pipelines.
- **Revised:** 2026-12-29: `StrokeDepth` is `DepthUse`, which also names the depth of occluders (ADR-0427 §3).
- **Revised:** 2026-12-24: the strokes of images and programs are fills of a segment (ADR-0524), several to a
  pass of §4, where each had a pass of its own.
- **Supersedes:**
  - [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
    for double-blended stroke overlaps only: §1's "no other variant" clause gains the `Depth16Unorm`
    pass pipelines, §3's `RenderTarget::begin_pass`, `CountedPass` and `PassAttachments` gain the
    pass's `DepthUse` and `Samples`, and the Consequence on overlapping stroke triangles goes
  - [ADR-0455](ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md)
    for §4's `PointMode::Lines` segment-by-segment dispatch when `points.len() >= 4` and the paint
    classifies as `SingleCoverage::Required` only: those pairs fold into one multi-subpath stroked
    `Path` so crossing segments share one depth step
  - [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
    for §1's `ProgramDraws` mesh form and §6's deferred list and pipeline count only: `ProgramDraws`
    gains single-coverage stroked mesh draws, and the warm-up's list holds the closed built-in
    `Depth16Unorm` `DepthUse::Strokes` variants
- **Related:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (the four-sample pass and subpixel stroke alpha scaling this decision runs inside),
  [ADR-0455](ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md)
  (§4, `PointMode::Polygon` as one open polyline and `PointMode::Lines` as paired segments),
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (§1 and §6, registered programs and background warmup of the closed built-in key space),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (§1 and §3, transient attachment accounting and hard-limit refusal in `MemoryLedger`),
  [ADR-0466](ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)
  (GPU-resident cached path meshes, whose positions buffer stays immutable under §2),
  [ADR-0467](ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md)
  (`FragmentShader` image slots and `ProgramDraws` uses),
  [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (§3, `EarlyZ`, which runs only on one-sample path-free segments and never shares a pass with tessellated strokes),
  [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md)
  (the portable two-target isolation pass for destination-sensitive modes under an antialiased clip)
- **Sources:** `flutter/flutter@c6699b11bc6ff92019980e85ed7bd9a493a8e928`
  `engine/src/flutter/impeller/entity/geometry/geometry.h:59-63`,
  `engine/src/flutter/impeller/entity/geometry/stroke_path_geometry.cc:792,821,824-826`,
  `engine/src/flutter/impeller/entity/contents/color_source_contents.h:214-220`,
  `engine/src/flutter/impeller/display_list/dl_dispatcher.cc:663-669`;
  `google/skia@7888148c779c` `src/gpu/graphite/render/TessellateStrokesRenderStep.cpp:112-120`,
  `src/gpu/graphite/render/CommonDepthStencilSettings.h:76-127`, `src/core/SkStroke.cpp`;
  `nical/lyon@2b484f04b017caaba7a3a6c00f523bc5237330a2` `crates/algorithms/src/stroke.rs:1-35`
  (`nical/lyon#982`); `gfx-rs/wgpu@v31.0.1` `wgpu-types/src/texture/format.rs:1010,1261-1264`,
  `wgpu-core/src/command/render.rs:2996-3007,3023-3028`,
  `wgpu-hal/src/gles/adapter.rs:1217,1336`, `wgpu-hal/src/vulkan/adapter.rs:1071`,
  `wgpu-hal/src/vulkan/conv.rs:790-799`, `wgpu-hal/src/dx12/command.rs:140-143`

## Context and problem statement

At `328e196c87`, paths from `crates/flui-engine/src/`:

| Fact | Evidence |
|---|---|
| `Tessellator` extrudes every path stroke, dashed stroke and fallback shape stroke with `lyon::tessellation::StrokeTessellator`, which emits overlapping triangles at path self-intersections, tight inner joins where the bend radius is below half the stroke width, and overlapping round or square caps and dashes | `record/tessellator.rs:10-15,500-620`, `record/tessellator/dash.rs` |
| Under `SrcOver` at `alpha = 0.5` over a black backdrop, each sample covered by two triangles of one stroke blends twice (`1 - (1 - 0.5)^2 = 0.75`, reading `192/255` instead of the stroke body's `128/255`) | ADR-0454 Consequences (`ADR-0454:473-474`) |
| `LayerDispatcher::render_points` draws `PointMode::Lines` by calling `FramePainter::draw_line` in a loop, one analytic `RectInstance` or stroke draw per pair, so two crossing pairs of one `draw_points` call blend twice at their crossing | `layers/dispatcher/commands.rs:168-171`, `record/batches/paths.rs:761-883` |
| Strokes painted with `Shader::Image` or `Shader::Fragment` tessellate through `StrokeTessellator` and record `DrawItem::ShaderFill(Box<ShaderFillOp>)` with `mesh: Some(ShaderFillMesh::Positions { .. })`, replayed in a one-sample pass with `depth_stencil: None` | `record/batches/gradients.rs:869-897,1143-1204`, `replay.rs:766-865` |
| Consecutive `SrcOver` tessellated draws under one scissor and clip merge into one `TessellatedBatch` and `DrawSegment::record_run` coalesces consecutive `DrawRun::Tess` and `DrawRun::*Gradient` spans into one `RecordedRun`; ordered shaders emit NDC `z = 0.0` (`shape.wgsl:52`, `gradients/linear.wgsl:83` where `instance.transform_translate.z == 0.0` on ordered runs) | `record/batches.rs:416-430`, `record/command_ir.rs:781-815`, `pipelines/variants.rs:881` |
| `RenderTarget::begin_pass` opens a four-sample colour pass on `SampleAttachments` (`key = (width, height, format)`, `sample_count = 4`, `RENDER_ATTACHMENT \| TRANSIENT_ATTACHMENT`) with `depth_stencil_attachment: None` | `frame/sample_pass.rs:120-146,289`, `resources/sample_attachments.rs:34-50` |
| `EarlyZState` holds a 2-slot single-sample `Depth32Float` LRU and never runs on a segment that holds a `DrawRun::Tess` run or a gradient mesh | `replay/flush/early_z.rs:55-68,572,714` |
| A stroke with `MaskFilter::blur` draws its silhouette into an `R8Unorm` mask with `BlendState::REPLACE` (`1.0`) before blurring, so overlapping triangles already cover its mask once | `record/batches/paths.rs:1042-1060`, `replay/path_shadow.rs:169` |

An SVG, Skia or Impeller stroke is a single geometric primitive: every covered sample of one stroke
draw blends with the destination at most once, whether the path loops over itself, turns sharply
inside its own half-width, overlaps its dash caps, or crosses segments within one
`PointMode::Lines` call. How does `flui-engine` give every non-idempotent stroke single coverage per
sample across Vulkan, Direct3D 12, Metal, GLES 3.0, WebGPU and WebGL2, with zero extra render
passes and zero depth traffic on passes that draw only fills and idempotent strokes?

## Decision drivers

- **One blend per covered sample per stroke draw:** self-looping paths, self-intersecting cubic
  curves, tight inner joins (`radius < stroke_width / 2`), overlapping caps and dashes, shadered
  strokes (`LinearGradient`, `RadialGradient`, `SweepGradient`, `ImageShader`, `FragmentShader`),
  and crossing segments of one `PointMode::Lines` call each cover an overlapped sample once in all
  29 blend modes, with or without an antialiased clip.
- **Zero cost where not needed:** a pass that holds only path fills, instanced shapes, glyphs,
  images and idempotent strokes (opaque unclipped `SrcOver`, `Src`, `Clear`, `Dst`) opens zero
  extra render passes, binds no depth or stencil attachment and clears no depth buffer.
- **No pass per translucent stroke:** `N` translucent solid or gradient strokes among rects, glyphs
  and fills in one segment draw inside the target's content pass without breaking and re-seeding
  the four-sample colour attachment.
- **Portable across all six backends:** Vulkan, Direct3D 12, Metal, OpenGL ES 3.0, WebGPU and
  WebGL2, with an exact byte size in `ADR-0461`'s `MemoryLedger`, atomic `(colour, depth)`
  admission, and graceful pass downgrade when the ledger's hard limit refuses the attachment.
- **Immutable cached vertices:** kept chunk recordings (`record/cache/splice.rs`) and `ADR-0466`'s
  GPU-resident path meshes splice and draw at any position in a pass without rewriting
  vertex coordinates or invalidating cached meshes.
- **Zero warm-frame pipeline builds:** background warmup (`ADR-0456`) warms the closed built-in
  `DepthUse::Strokes` key space and registered stroked-mesh fragment programs over existing
  `wgpu::ShaderModule`s.

## Considered options

1. Per-draw depth test and write (`CompareFunction::Greater`) in a transient `Depth16Unorm`
   attachment from `PassAttachments`, attached only to passes that draw a non-idempotent stroke,
   with each stroke's constant depth `z = step / 65535.0` supplied through `RenderPass::set_viewport`
   and `PointMode::Lines` folded into one multi-subpath stroke when non-idempotent.
2. Two-draw stencil cover-then-clear per non-idempotent stroke in a `Stencil8` attachment.
3. CPU stroke-to-nonzero-fill or boolean union before tessellation (`lyon_algorithms`
   `Stroker::stroke_to_fill` into `FillTessellator`, or `kurbo` / `linesweeper`).
4. Per-stroke offscreen alpha-mask isolation pass (draw opaque into a tight offscreen, then
   composite with the stroke's alpha and blend mode).

## Decision

Chosen option: 1. Both Impeller (`kPreventOverdraw`, `color_source_contents.h:217-220`) and Skia
Graphite (`TessellateStrokesRenderStep::Regular`, `TessellateStrokesRenderStep.cpp:112-120`) use
per-draw `Greater` depth testing inside their 4x MSAA pass because per-sample hardware depth
rejects overlapping triangles of the same stroke in a single draw call with `O(N)` extrusion on the
CPU. Option 1 goes further than Impeller by attaching `Depth16Unorm` only to passes whose runs
contain a non-idempotent stroke and by supplying the monotonic depth step through the viewport
depth range `[z, z]`, so neither WGSL shaders nor cached/resident vertex buffers change.

### §1. Which strokes require single-coverage depth (`SingleCoverage`)

A tessellated stroke draw (a `PaintStyle::Stroke` path, a dashed stroke, a tessellated `draw_line`
or fallback stroked shape, `PointMode::Polygon`, or `PointMode::Lines` below) is classified at
recording, after `ADR-0454 §5`'s subpixel hairline widening and alpha scaling
(`effective_stroke_paint`), into:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SingleCoverage {
    /// Applying the per-sample blend twice equals applying it once.
    NotNeeded,
    /// Overlapping triangles of this draw would double-blend a sample.
    Required,
}
```

- **Stroked `Shader::Image` and stroked `Shader::Fragment` (a `ShaderFill` of
  `ShaderFillGeometry::Mesh` recorded from a stroke):** always `SingleCoverage::Required`, because sampled
  image texels and fragment program outputs can carry `alpha < 1.0` at any fragment. Boxes, filled paths and
  the meshes of `draw_vertices` (`ShaderFillGeometry::TexturedMesh`) are not strokes and
  stay `SingleCoverage::NotNeeded`.
- **Solid and gradient strokes:** `SingleCoverage::NotNeeded` holds when all three hold:
  1. No antialiased clip covers the draw (`!state.clip_chain_ref().has_antialias()`), so clip
     coverage is `0.0` or `1.0` at every sample (under an antialiased clip, `0.0 < clipAlpha < 1.0`
     at the clip boundary blends twice even for an opaque source).
  2. The blend mode is `Dst`, `Clear`, `Src`, or `SrcOver` (including an `AdvancedShapeOp`'s
     foreground pass, which draws into a clear offscreen under `SrcOver` before the single-sample
     advanced composite, `record/batches.rs:367`).
  3. For `SrcOver` (and an `AdvancedShapeOp` foreground), the stroke's effective source alpha is
     `1.0` everywhere: `effective_paint.color.alpha() == 1.0` for a solid or `Shader::Solid` paint
     (so a subpixel stroke whose alpha `ADR-0454 §5` scaled below `1.0` is `Required`), and for a
     gradient stroke every stop's effective alpha is `1.0`.

  Every other solid or gradient tessellated stroke is `SingleCoverage::Required` (including opaque
  strokes in non-idempotent Porter-Duff modes such as `Plus`, `Xor`, `Modulate`, `SrcOut`, `DstOut`
  and `DstAtop`).

Path fills (`PaintStyle::Fill`, planar from `FillTessellator`), mask-blurred strokes
(`MaskFilter::blur`, `BlendState::REPLACE` into `R8Unorm`), and single-segment analytic `draw_line`
quads (`RectInstance`) are always `SingleCoverage::NotNeeded`.

For `Canvas::draw_points(PointMode::Lines, points, paint)`:

- When `points.len() < 4` (at most one segment), or when `paint` under the active clip classifies
  as `SingleCoverage::NotNeeded`, `LayerDispatcher::render_points` keeps calling
  `FramePainter::draw_line` per pair so opaque `SrcOver` line lists batch as analytic
  `RectInstance`s with zero tessellation.
- When `points.len() >= 4` and `paint` classifies as `SingleCoverage::Required`, `render_points`
  builds one multi-subpath `Path` (`move_to(start); line_to(end)` for each `[start, end]` pair in
  `points.as_chunks::<2>().0`) and records it as one `PaintStyle::Stroke` `draw_path` call
  (superseding ADR-0455 §4 for that case). Each open subpath keeps its own `StrokeCap`s and dash
  walk, and all pairs of the call share one stroke draw and one depth step, matching Impeller's
  `reuse_depth` loop (`dl_dispatcher.cc:663-669`) while keeping `flui-engine`'s curve and dash path
  cache.

### §2. Monotonic pass-local depth steps, run bounds, and `CountedPass::depth_use`

`TessellatedBatch` (`record/command_ir.rs`), `GradientRun` (when `mesh.is_some()`), `ShaderFill`
(`Required` only for the mesh of a stroke), and `ADR-0466`'s `ResidentMeshDraw`
carry `single_coverage: SingleCoverage`:

- Two draws merge into one `TessellatedBatch` (or one multi-instance `ResidentMeshDraw` range) only
  when both have `SingleCoverage::NotNeeded`: each `SingleCoverage::Required` stroke keeps its own
  batch boundary so replay assigns its own depth step.
- `DrawSegment::record_run` (`record/command_ir.rs:781-815`) tracks the count of
  `SingleCoverage::Required` batches inside the open `RecordedRun` and refuses to merge a
  consecutive `DrawRun::Tess` or `DrawRun::*Gradient` span once that `RecordedRun` would exceed
  `u16::MAX` (`65_535`) `SingleCoverage::Required` batches, starting a new `RecordedRun` instead.
  Every `RecordedRun` therefore holds at most `65_535` single-coverage steps, and `ordered::pass_end`
  caps each pass's `cursor..pass_end` slice at `65_535` steps while always advancing `cursor` by at
  least one run. A `65_536`-th step closes the pass and opens a seeded continuation pass whose
  transient depth clears back to `0.0` and restarts its step at `0`.

`CountedPass` (`device/encoder.rs`) exposes the depth attachment state granted when the pass opened,
mirroring `CountedPass::samples`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DepthUse {
    Absent,
    Strokes,
    Occluders,
}

impl CountedPass<'_> {
    pub(crate) fn samples(&self) -> Samples;
    pub(crate) fn depth_use(&self) -> DepthUse;
    pub(crate) fn step_single_coverage(&mut self, depth: PassDepth, size: (u32, u32));
}
```

Replay branches on `pass.depth_use()`, never on the requested flag alone: when a hard-limit
double-downgrade (§3) opens a pass at `(Samples::One, DepthUse::Absent)`, `pass.depth_use()`
answers `Absent` and replay binds depth-free pipelines (`depth_stencil: None`) instead of faulting
`wgpu` validation.

Inside a pass where `pass.depth_use() == DepthUse::Strokes` (with the pass's viewport extent
`(pass_w, pass_h)` within its attachment's pixel dimensions: `viewport_size` on content passes,
`crop.region` in `isolation_pass`), the pass itself counts its
steps from `0`, so every route that draws in it takes the next one:

- Before encoding a `SingleCoverage::Required` batch, replay calls `pass.step_single_coverage`,
  which advances the step (in `1..=65_535`), computes `z = f32::from(step) / 65535.0` and sets the
  viewport to the pass's extent at depth `z..=z`. Replay binds the single-coverage pipeline
  (`depth_compare: CompareFunction::Greater, depth_write_enabled: true`) and issues `draw_indexed`.
- A draw that is not `SingleCoverage::Required` leaves the viewport where the last stroke put it:
  its pipeline in that pass uses `depth_compare: CompareFunction::Always, depth_write_enabled:
  false`, so the depth it draws at decides nothing, and a stroke costs one viewport change, not two.

Why `set_viewport(0.0, 0.0, pass_w as f32, pass_h as f32, z, z)` is exact on all six backends:

- WebGPU (`wgpu-core/src/command/render.rs:2996-3007,3023-3028`), Vulkan, Direct3D 12, Metal,
  OpenGL ES 3.0 (`glDepthRangef(z, z)`) and WebGL2 accept `0.0 <= depth_min <= depth_max <= 1.0`
  within the pass attachment's dimensions, `z == z` included, and map every NDC `z_ndc` (`0.0` in
  `shape.wgsl:52`, `image_shader.wgsl`, `fragment_program_host.wgsl`, `radial.wgsl`, `sweep.wgsl`,
  and `gradients/linear.wgsl:83` where `instance.transform_translate.z == 0.0` on ordered runs, or
  `-1.0` after Naga's GLES clip-space remap) to constant framebuffer depth `z`.
- Because `f32` has 24 significand bits and `65_535 < 2^16`, `(f32::from(step) / 65535.0) * 65535.0`
  differs from the integer `step` by less than `0.004` `Depth16Unorm` quantization steps / LSBs
  (`65535 * 2^-24`), far inside the `0.5` LSB rounding threshold, so hardware `Depth16Unorm`
  conversion (`round(z * 65535.0)`) stores the distinct integer `step` for every `step` in
  `1..=65_535`. The first triangle of stroke `step` covering sample `s` sees `step > stored`,
  writes `step`, and blends once; every later triangle of the same stroke covering sample `s` sees
  `step > step` (false) and is rejected before blending; stroke `step + 1` later in the pass sees
  `step + 1 > stored` (true) and composites over stroke `step` and over any fills or rects drawn
  between them.
- Neither WGSL shaders, `record/cache/splice.rs` nor the mesh pages of `ADR-0466` store or
  patch a depth coordinate: a kept chunk spliced into a pass after any number of earlier
  translucent strokes receives the pass's next step at replay.

### §3. Transient `Depth16Unorm` attachment in `PassAttachments`, atomic admission, and passes

`RenderTarget::begin_pass` gains `depth_use: DepthUse`, derived from whether the pass's
`cursor..pass_end` runs contain any `SingleCoverage::Required` batch:

- When `DepthUse::Absent`, `begin_pass` sets `depth_stencil_attachment: None` and returns a
  `CountedPass` with `depth_use() == DepthUse::Absent`. Passes with only fills, shapes,
  glyphs, images and idempotent strokes allocate and clear zero depth bytes.
- When `DepthUse::Strokes`, `PassAttachments` (`resources/pass_attachments.rs`) lends a
  transient `wgpu::TextureFormat::Depth16Unorm` view at the pass's resolved `(width, height)` and
  `Samples` (`AttachmentKey { width, height, format, samples }`), created with
  `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT` (without the second in a browser that does not know
  it, ADR-0542 §2) and attached with
  `depth_ops: Some(Operations { load: LoadOp::Clear(0.0), store: StoreOp::Discard })`,
  `stencil_ops: None`.
- `Depth16Unorm` is chosen over `Depth24Plus` and `Depth32Float`: `wgpu` guarantees `Depth16Unorm`
  with `MULTISAMPLE_X4` and `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT` on every backend including
  GLES 3.0 and WebGL2 (`wgpu-types/src/texture/format.rs:1010`,
  `wgpu-hal/src/gles/adapter.rs:1217,1336`), reports an exact `block_copy_size(None) == Some(2)`
  (`format.rs:1262`, where `Depth24Plus` returns `None`) for `MemoryLedger` accounting, and costs
  `2` bytes per sample (`8` bytes/pixel at 4 samples: `16,588,800` B at `1920x1080`, `66,355,200` B
  at `3840x2160`, half of `Depth32Float`). On tile-based GPUs `TRANSIENT_ATTACHMENT` with `Clear` +
  `Discard` keeps the depth buffer in tile memory.
- An early-Z pass takes its single-sample `Depth32Float` from the same cache (ADR-0542 §2), another entry: `EarlyZ`
  never admits a segment with tessellated geometry (`DrawSegment::early_z_has_a_pipeline_for_all`), so the two
  mechanisms never share a pass.
- **Strokes of images and programs (`FillPass::Stepped`,
  [ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md) §2):**
  a run of them is drawn in a pass requesting `(Samples::One, DepthUse::Strokes)`, beside other such runs
  alone, where each takes the next step; one that keeps its coverage apart takes the first step of its
  isolation pass.
- **Portable coverage isolation (`isolation_pass`, `replay/flush/coverage.rs`):** when an
  isolated `Tess` or `Gradient` mesh batch has `SingleCoverage::Required`, `isolation_pass`
  requests a `Depth16Unorm` attachment of `crop.region`'s size and the pass's sample count (ADR-0454 §4)
  from `PassAttachments`; when granted (`pass.depth_use() == DepthUse::Strokes`), it takes
  the pass's first step over `crop.region`'s size, and when refused by the hard limit
  it opens with `depth_stencil_attachment: None` (`DepthUse::Absent`) and binds the depth-free
  isolation pipeline.
- **Atomic pair admission and hard-limit downgrade:** `PassAttachments` charges `Depth16Unorm`
  entries to `ADR-0461`'s `MemoryLedger` under `MemoryHolderKind::PassAttachments` (pinned
  while the open frame holds them, transient when idle, aged at `IDLE_EVICTION_DRAWS`). When a
  four-sample pass asks for both a colour attachment and a `Depth16Unorm` attachment,
  `PassAttachments` sums the bytes of whichever of the two keys are not already cached and checks
  that sum in one `MemoryLedger::admit` call before creating either texture, so a failed depth
  admission never creates and strands a 4-sample colour texture. If the 4-sample pair exceeds the
  hard limit, `begin_pass` downgrades to `Samples::One` (counting `GpuWork::sample_downgrades`) and
  requests `(Depth16Unorm, Samples::One)` (`2` bytes/pixel, `16,588,800` B at `3840x2160`),
  preserving single-coverage blending at one sample. If the hard limit refuses the 1-sample
  `Depth16Unorm` attachment too, `begin_pass` opens at `(Samples::One, DepthUse::Absent)` with
  `depth_stencil_attachment: None` and logs a debug downgrade event: a memory refusal degrades the
  pass and never drops the frame.

### §4. Pipelines and closed-space background warmup

A pass with `pass.depth_use() == DepthUse::Strokes` binds pipelines carrying
`DepthStencilState { format: Depth16Unorm, .. }`:

- **Single-coverage stroke pipelines** (`depth_write_enabled: true`,
  `depth_compare: CompareFunction::Greater`):
  - `PipelineVariants` shape and `GradientPipelines` mesh at `Samples::Four` (and at `Samples::One`
    on demand when a pass downgrades);
  - `ShapeIsolation` and `GradientIsolation` at `Samples::Four`, and at `Samples::One` on demand where
    the isolation is downgraded (`isolation_pass`);
  - `ImageShader` with `ShaderGeometryKind::Mesh` at `Samples::One` for every `mode` in
    `COEFFICIENT_MODES` where `!coverage_must_not_fold(mode)` (`SrcOver`, `Dst`, `DstOver`,
    `DstOut`, `SrcAtop`, `Xor`, `Screen`; an advanced mode draws by `SrcOver` into a layer, and any other by the one
    pipeline that leaves colour and coverage apart, `FillOutput`, `pipelines/fragment_program.rs`);
  - `FragmentProgram` stroked-mesh draws at `Samples::One`: `ProgramPipelineKey` and
    `ProgramDraws` (`pipelines/registered.rs:25`, gaining `ProgramDraws::stroked_mesh(self, stroked: bool) -> Self`)
    distinguish a stroked mesh (`DepthUse::Strokes`) from a filled mesh (`DepthUse::Absent`).
- **Passthrough pipelines** (`depth_write_enabled: false`,
  `depth_compare: CompareFunction::Always`), bound by non-stroke draws sharing a four-sample
  `DepthUse::Strokes` pass: its seed and its closing draw, the runs' pipelines,
  `TextureComposite`, `ExternalYuv`, quad gradients, and `SingleCoverage::NotNeeded` shape/gradient
  meshes at `Samples::Four` (and at `Samples::One` on demand when downgraded).

Every depth-bearing variant reuses the compiled `wgpu::ShaderModule` of its depth-free twin.
The warm-up's list (`DeferredPipeline::unlikely`, ADR-0513 §4) holds the entire closed built-in
`DepthUse::Strokes` key space, built off the frame thread through `wgpu::PipelineCache`
(superseding ADR-0456 §6's deferred count while preserving ADR-0456's `pipeline_builds == 0`
invariant for every built-in 2D draw once warmed); none of it is among the likely pipelines a first frame
draws with. The registered stroked-mesh fragment programs are built ahead with the other programs.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Overlapped vs non-overlapped interior pixels of a `SrcOver` `alpha = 0.5` stroke over black (`self_looping_path`, `crossing_point_mode_lines`, `looping_cubic_curve`) | within `2/255` of `128/255` (`192/255` without this record fails) | `self_looping_path`, `crossing_point_mode_lines`, `looping_cubic_curve` |
| Extra render passes and depth attachment creations on a frame of opaque `SrcOver`, `Src` and `Clear` strokes and path fills | `0` extra render passes, `0` depth textures created, `0` depth bytes charged | `opaque_strokes_open_no_extra_pass_and_take_no_depth_attachment` |
| Extra render passes for `100` translucent `SrcOver` strokes interleaved with rects, glyphs and fills in one segment | `0` extra render passes (`render_passes == 1`) | `translucent_strokes_share_their_content_pass` |
| Warm-frame pipeline builds and heap allocations on a frame drawing every built-in translucent stroke route and a registered stroked-mesh `FragmentProgram` after `GpuContext` warmup | `pipeline_builds == 0`, `0` warm-frame allocations | `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline`, `warm_frame_allocations`, `building_every_deferred_pipeline_leaves_none_to_build` |

### Consequences

- Good, because every translucent or non-idempotent stroke (solid, gradient, `ImageShader`,
  `FragmentShader`, dashed, subpixel-widened or `PointMode::Lines`) covers each sample at most once
  in one draw call, with `O(N)` `StrokeTessellator` extrusion and zero WGSL or cached-vertex
  changes.
- Good, because passes without a `SingleCoverage::Required` stroke allocate and clear zero depth
  bytes and run the existing depth-free pipelines.
- Good, because `Depth16Unorm` is guaranteed at 4 samples on all six backends, has an exact 2-byte
  per-sample ledger size (half of `Depth32Float` and half of emulated `Stencil8` on Direct3D 12 and
  desktop Vulkan), admits atomically with the colour attachment, and stays in tile SRAM on TBDR
  GPUs.
- Bad, because a pass that draws one small translucent stroke on a full-window target attaches and
  clears a target-sized 4-sample `Depth16Unorm` buffer (`66,355,200` B transient at `3840x2160`,
  reduced to the damage rect's 64 px-aligned size on partial frames once `ADR-0464` lands).
- Bad, because the warm-up builds `Depth16Unorm` twins over existing shader modules, which grows the rest
  of its list and none of the likely one (ADR-0513 §4).
- Bad, because consecutive `SingleCoverage::Required` strokes do not merge into one `draw_indexed`
  call: each issues its own `set_viewport` and `draw_indexed` inside the shared render pass.

### Confirmation

- Readback tests in `crates/flui-engine/src/tests/`:
  - `self_looping_path`: a stroked `Path` loop crossing itself at `90°` and at `17°` with `SrcOver`
    `alpha = 0.5` (`stroke_width = 20.0`) over an opaque black backdrop reads `128/255` within
    `2/255` in both the non-overlapping arms and the crossing interior, and so do a stroked
    `ImageShader` with `alpha = 0.5` texels and a stroked `FragmentProgram` returning `alpha = 0.5`.
  - `crossing_point_mode_lines`: `Canvas::draw_points(PointMode::Lines, ...)` with two crossing
    segments and three pairwise-crossing segments at `alpha = 0.5` reads `128/255` within `2/255` at
    each crossing and keeps `StrokeCap::Round` and `StrokeCap::Square` caps at each segment end.
  - `looping_cubic_curve`: a single self-intersecting cubic Bézier (`cubic_to` loop) stroked at
    `alpha = 0.5` reads `128/255` within `2/255` across the loop intersection and tight inner bend.
  - `tight_inner_join_and_overlapping_dash_caps_cover_once`: a `StrokeJoin::Miter` / `Round` V-turn
    with inner radius below `stroke_width / 2`, a subpixel-thin opaque stroke widened and alpha-scaled
    by `ADR-0454 §5`, an opaque `BlendMode::Xor` self-crossing stroke, and a dashed stroke whose
    `StrokeCap::Round` caps overlap across a short gap each blend covered samples once (including
    under an antialiased `RRect` clip on both dual-source and `without_dual_source_blending`
    renderers, exercising `isolation_pass` with `crop.region` viewport bounds).
  - `two_crossing_translucent_strokes_composite_in_painters_order`: red `alpha = 0.5` followed by
    blue `alpha = 0.5` (with a filled rect between them, and again with the second stroke replayed
    from a spliced kept chunk recording) composites blue over red (`192/255` combined alpha,
    blue-weighted RGB) at their mutual crossing while each stroke's own self-loop stays at `128/255`.
- Counting and resource tests:
  - `opaque_strokes_open_no_extra_pass_and_take_no_depth_attachment`: opaque `SrcOver`, `Src` and
    `Clear` self-crossing strokes and `PointMode::Lines` open `1` render pass and record `0`
    `Depth16Unorm` entries in `PassAttachments`.
  - `translucent_strokes_share_their_content_pass`: `100` translucent strokes interleaved with
    rects, glyphs and fills draw in `1` four-sample render pass and reuse `1` `Depth16Unorm` entry
    across frames; a unit test of `DrawSegment::record_run` and `ordered::pass_end` over `65_536`
    single-coverage batches splits into two `RecordedRun`s and two passes of `65_535` and `1`
    steps without overflow.
  - `stroke_depth_hard_limit_downgrades_without_dropping_the_frame`: under budgets where 4-sample
    colour + 4-sample depth exceeds `MemoryLedger::hard_limit()` (creating zero stranded 4-sample
    colour textures and falling back to 1-sample depth, still single-coverage) and where 1-sample
    depth also exceeds the hard limit (`CountedPass::depth_use() == DepthUse::Absent`,
    binding depth-free pipelines), the frame presents and counts `GpuWork::sample_downgrades`.
- Parity row in `crates/flui-native/platform-parity.toml`: `self_looping_path` and
  `looping_cubic_curve` owed on Metal, Direct3D 12, GLES 3.0 and WebGL2.

## Pros and cons of the options

### 1. Per-draw `Greater` depth step in transient `Depth16Unorm`

- Good, because each stroke draws once (`O(N)` CPU extrusion, 1 `draw_indexed` per stroke), zero
  extra render passes open, cached/resident vertex buffers and WGSL shaders stay untouched, and
  `Depth16Unorm` is 2 bytes/sample natively on every backend.
- Bad, because passes holding a non-idempotent stroke attach a target-sized transient `Depth16Unorm`
  buffer and bind depth-compatible PSO variants, and consecutive non-idempotent strokes do not
  merge into one `draw_indexed` call.

### 2. Two-draw stencil cover-then-clear in `Stencil8`

- Good, because one 1-bit stencil state handles arbitrary stroke counts in a pass without a
  65,535-step counter, and non-stroke pipelines need only `StencilState::default()` passthrough.
- Bad, because every non-idempotent stroke issues **two** draw calls (cover + clear), doubling
  command-buffer draws, vertex shading and rasterization over stroke triangles.
- Bad, because `Stencil8` has no standalone hardware format on Direct3D 12
  (`wgpu-hal/src/dx12/command.rs:140-143`, backed by 32-bit `DXGI_FORMAT_D24_UNORM_S8_UINT`, 4
  bytes/sample) or on desktop Vulkan adapters without optional `VK_FORMAT_S8_UINT`
  (`wgpu-hal/src/vulkan/adapter.rs:1071`, `vulkan/conv.rs:790-799`, emulated on `D24_UNORM_S8_UINT`,
  4 bytes/sample): it costs **twice** the VRAM and non-tiling clear bandwidth of `Depth16Unorm` while
  `block_copy_size` (`1` B) under-reports its real driver allocation by 4x to `MemoryLedger`.

### 3. CPU stroke-to-nonzero-fill or boolean union

- Good, because the GPU receives a planar non-overlapping triangle mesh, so passes attach no depth
  or stencil buffer, consecutive translucent strokes merge into one `draw_indexed` call, and no
  depth PSO variants exist.
- Bad, because converting an offset stroke outline into a non-overlapping mesh replaces `O(N)`
  extrusion with curve offsetting plus an `O((K + I) log K)` Bentley-Ottmann sweep-line fill
  tessellation (`FillTessellator` or `linesweeper`), paid on the CPU for every uncached stroke
  (animated widths, animated dash offsets, moving curves crossing scale buckets).
- Bad, because `lyon_algorithms`'s `Stroker::stroke_to_fill` (`nical/lyon#982`,
  `crates/algorithms/src/stroke.rs`) is unreleased on crates.io (`lyon_algorithms 1.0.22` lacks it)
  and outputs self-overlapping contours whose `f32` sweep-line triangulation can invert winding or
  return `FillError` on tight cusps, 180-degree turnarounds and nearly tangent offset curves.

### 4. Per-stroke offscreen alpha-mask isolation pass

- Good, because drawing opaque into a tight single-channel offscreen and compositing once needs no
  depth or stencil buffer.
- Bad, because `N` translucent strokes in a frame break the target's content pass `N` times,
  opening `2N + 1` render passes and paying `N` full-target seed copies and 4x resolves (`ADR-0454 §3`),
  defeating the zero-pass-per-path bar.

## More information

- Impeller (`flutter/flutter@c6699b11bc6ff92019980e85ed7bd9a493a8e928`):
  `StrokePathGeometry` and `StrokeSegmentsGeometry` tag their result `GeometryResult::Mode::kPreventOverdraw`
  (`geometry.h:59-63`, `stroke_path_geometry.cc:792,821`), which `ColorSourceContents` renders with
  `depth_write_enabled = true` and `depth_compare = CompareFunction::kGreater` against the
  `EntityPass` depth buffer (`color_source_contents.h:214-220`), and `DlDispatcherBase::drawPoints`
  shares one depth clip slice across segments of `DlPointMode::kLines` (`dl_dispatcher.cc:663-669`).
- Skia Graphite (`google/skia@7888148c779c`): `TessellateStrokesRenderStep::Regular` omits
  `kAllowsSelfIntersection` so Graphite assigns a unique painter's-order depth and eliminates
  self-intersection double-blending via the pass's `Greater` depth test
  (`src/gpu/graphite/render/TessellateStrokesRenderStep.cpp:112-120`).
- Revisit Option 3 only if a released, `f64`-stable stroke boolean flattener benchmarks faster than
  `StrokeTessellator` + `Depth16Unorm` on dynamic 200-stroke chart animations and non-tiling 4K
  desktop targets.
