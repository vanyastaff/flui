# ADR-0454: A 2D pass that draws a tessellated edge draws at four samples and resolves into its target's image

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Revised:** 2026-12-16: the decision moves from four samples on every content target (option 1,
  built at `045982d477`) to four samples on each pass that draws tessellated geometry, whose
  samples end with the pass (option 9). A pass without such geometry keeps one sample, no
  multisample attachment outlives its pass, and the attachments live in a cache that the engine's
  memory ledger bounds.
- **Revised:** 2026-12-24: `ResidentMesh` and the `GradientGlyph` of ADR-0509 are named among the kinds §1 builds at
  both counts.
- **Revised:** 2026-12-24: the `Four` pipelines are placed in the warm-up's lists (ADR-0513 §4), where a first
  set and a deferred list held them.
- **Revised:** 2026-12-24: §1 no longer names a shader fill among the composites with a pass of their own (ADR-0524).
- **Revised:** 2026-12-26: §3's attachment cache serves the 3D scenes and early-Z as well, an entry has a sample count, and a pass
  takes the attachments it needs together ([ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md) §2).
- **Revised:** 2026-12-29: a path filled as tiles stays among the draws of early-Z (ADR-0427 §3); one drawn from triangles
  leaves it.
- **Revised:** 2026-12-28: §4's portable isolation draws a shape with edges at four samples, where it drew every
  shape at one: the same edge was smooth without a clip mask and hard under one.
- **Revised:** 2026-12-30: §5 cuts the corners of a stroke it widens to a limit of `2 + limit * w` (ADR-0455 §3).
- **Superseded-by:**
  - [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
    for §3's byte bound of the attachment cache and its refusal by that bound only: the ledger's
    budget and hard limit bound the attachments, and a refusal by the hard limit is what downgrades
    a pass for memory.
  - [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md)
    for §2 and §3's candidate target only: a retained frame draws into its single retained image in
    place, and a partial frame's rect-sized pass copies its resolve scratch into that retained
    image (seeding from it only on a later `Four` pass after a break).
  - [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
    for double-blended stroke overlaps only: §1's "no other variant" clause gains the `Depth16Unorm`
    pass pipelines, §3's `RenderTarget::begin_pass`, `CountedPass` and `PassAttachments` gain the
    pass's `DepthUse` and `Samples`, and the Consequence on overlapping stroke triangles goes.
  - [ADR-0482](ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)
    for the area a `Four` pass covers only: the rejection of option 10, and §3's attachment of the
    target's size (of the damage rect's in a partial frame). A pass draws at four samples over up to
    four rects that hold its edges where they cost less.
  - [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
    for the fills its §4 draws as tiles only, a solid anti-aliased fill in an absorbing mode
    that the tiles do not refuse: such a fill is tiles of its contour covered by area in a pass
    at one sample, and two of them that meet leave at most a quarter of the background along
    their edge. A fill whose paint sets `Paint::shares_edges` and a fill the tiles refuse keep
    §4.
  - [ADR-0520](ADR-0520-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)
    for the strokes its §1 draws as tiles only: such a stroke is tiles of its outline, at one
    sample and at its true width, so §4 and §5 hold for the strokes that are still tessellated.
  - [ADR-0527](ADR-0527-a-blend-mode-is-a-factor-of-the-source-and-a-weight-of-what-is-under-it.md)
    for §4's close of a segment after a tessellated draw of another mode than `SrcOver` only, and for
    `Screen` and `Multiply`, which it draws in the pass of their neighbours where §4 counts them among the
    advanced modes: two draws that may be isolated are kept apart as batches, and a segment goes on.
  - [ADR-0551](ADR-0551-what-four-samples-cost-a-pass-is-admitted-whole-and-a-refusal-costs-it-its-samples.md)
    for §3's scratches only: a pass asks for its attachments and scratches at once, and a refused
    scratch is a downgrade, not a refused frame.
  - [ADR-0559](ADR-0559-a-picture-between-pixels-covers-its-sides-in-its-own-draw.md)
    for §6's rule for an image only: a picture between pixels covers its sides in its own draw, in a pass at
    either count.
- **Supersedes:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md), its sentences
  on the SSAA tile only (SSAA `Plus` resolving an independent geometry plane, the tile skipped
  before admission, SSAA destinations carrying their backing textures); the portable isolation of
  a direct primitive stays, and §4 states the count of its geometry pass. The parts of
  [ADR-0057](ADR-0057-coverage-correct-blending-is-capability-gated.md),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  and [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  that name the SSAA tile, and the sentence of
  [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md) that
  counts its key space as kinds times blend modes together with its deferred list's contents and
  counts (§1), a rule
  [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  now states whole; each lists this record in its own header
- **Related:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md) (a view-only
  target draws what does not read its destination),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (its option 5, memoryless attachments, is built here for every multisample attachment),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) (a clip mask's coverage),
  [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 (a hairline is one device pixel),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (its Line row: an analytic line),
  [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (early-Z, which admits no pass of §3's four-sample kind),
  [ADR-0404](ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md) (WebGL2 is a
  target)
- **Sources:** `gfx-rs/wgpu@v31.0.1` `wgpu-hal/src/gles/adapter.rs:437`, `:1195-1206`,
  `wgpu-types/src/texture.rs:197-206`, `wgpu-types/src/adapter.rs:216`,
  `wgpu-core/src/command/render.rs:824-828`, `:1646-1653`, `wgpu-core/src/device/resource.rs:1979-1988`;
  `google/skia@673110b26e6def7cd6194884158a2fa6868245c0` `src/core/SkDraw.cpp:820-840`,
  `src/gpu/graphite/Renderer.h:312`, `src/gpu/graphite/draw/DrawList.cpp:88`,
  `src/gpu/graphite/RenderPassDesc.cpp:73`, `:81-92`, `src/gpu/graphite/Device.cpp:473-489`;
  `flutter/engine@871d4811d1eff8a4c6c1bc69d858684a7623cd2e impeller/entity/geometry/stroke_path_geometry.cc:23-25`,
  `:568-596`; [Flutter, *Anti-aliasing*](https://docs.flutter.dev/perf/antialiasing);
  [*Introducing Skia Graphite*](https://blog.google/chromium/introducing-skia-graphite-chromes/)
  (2025-07-08); linebender/vello#1380; flutter/flutter#197444, #198455, #138682, #188590

## Context and problem statement

`flui-engine` antialiases an instanced shape analytically. Until `3fbc92e64b` it antialiased a
large path through a 2x supersampled tile of five passes and two textures, and drew every other
path edge aliased; `045982d477` deleted the tile and draws every 2D content target at four
samples. At `045982d477`, paths from `crates/flui-engine/src/`:

| Fact | Where |
|---|---|
| Rect, rounded rect, oval and superellipse instances compute coverage in the fragment shader over a quad dilated 1.5 device px past the shape; an undashed, shaderless `SrcOver` line is an analytic quad too. An image quad filters its texels and computes no coverage at its edge | `shaders/rect_instanced.wgsl:100-113`, `try_draw_sdf_line` in `record/batches/paths.rs`, `shaders/texture_instanced.wgsl` |
| Every content target draws at four samples, a path-free one included: the painter takes the root's attachment from the texture pool on every frame, never transient, and each layer and filter offscreen takes its own. `PipelineKey` carries `Samples`, `Four` for every content family | `painter.rs:674`, `TexturePool::acquire_msaa` (`resources/texture_pool.rs:257`), `layers/offscreen.rs:109`, `:342`, `layers/image_filter.rs:138`, `pipelines/variants.rs:27`, `:59` |
| At a break the attachment's samples are stored and the resolve deferred; a root that loads is seeded by a copy and a full-target quad; a target given as a view only and asked to load is cleared to transparent | `RenderTarget::intermediate` and `with_ops` (`frame.rs:103`, `:111`), `seed_msaa_from_texture` (`replay/flush.rs:1004`), `painter.rs:714`, `:727` |
| Early-Z's depth attachment has four samples and is cached by viewport size alone. Early-Z admits no segment that holds a `DrawRun::Tess` run or a gradient run with a mesh | `replay/flush/early_z.rs:144`, `:497`, `:647` |
| A tessellated draw in any mode other than `SrcOver` closes its segment; a segment replays its runs in recorded order | `record/batches.rs:403`, `replay/flush/ordered.rs:1-4` |
| A stroke whose mean device width is below one pixel is widened to one pixel in every mode, and its alpha is scaled by that width in the `Absorbing`, `Saturating` and `Advanced` modes | `effective_stroke_paint` (`record/batches/paths.rs:1409`) |
| Under an antialiased clip, a draw whose coverage cannot fold into alpha (`Plus` on every device, the `Replacing` and `Masking` modes without `DUAL_SOURCE_BLENDING`) is drawn into a single-sample premultiplied and coverage scratch and composited | `run_needs_portable` (`replay/flush/coverage.rs:23`), `coverage_must_not_fold` and `needs_portable` (`pipelines/variants.rs:264`, `:278`) |
| A partial frame copies the committed image into a candidate and redraws each damage rect scissored to it, starting with an opaque background draw that covers the rect | `frame/retained_target.rs:213`, `damage::begin_partial` (`frame/damage.rs:175`) |
| The prepared-resource budget is 256 MiB and excludes pools and caches; the texture pool keeps 64 MiB idle and evicts a texture idle for 120 frames | `device/domain.rs:1-2`, `:49-55`, `resources/texture_pool.rs:13`, `:17` |

The engine runs on Vulkan, Metal, Direct3D 12, GLES 3.0 and WebGL2 with no compute shader,
storage buffer or indirect draw. Which route gives every tessellated fill and stroke edge, in
each of the 29 blend modes and under any clip, its coverage without a pass per path, on all
five, and costs nothing where no such edge is drawn?

## Decision drivers

- Every tessellated edge: fills of any size, strokes, dashes and hairlines, in the 14
  Porter-Duff and the 15 advanced modes, with and without an antialiased clip. A mode that
  changes pixels a transparent source covers (`Replacing`, `Masking`) gets coverage too, not an
  aliased exception.
- No render pass and no texture per path in a Porter-Duff mode: 0 extra passes a path (5 with
  the tile), 0 aliased edges in goldens of strokes, dashes, small fills and the 29 modes.
- A pass that draws no tessellated edge costs what it cost at `3fbc92e64b`: no multisample
  attachment, the same passes, copies and pipelines. A path scene's frame is no slower than with
  the tile on a GPU without tile memory, at 1920x1080 and 3840x2160, and a frame with one small
  path pays a bounded amount for it.
- The bytes held for antialiasing have one owner and are counted by the engine's memory ledger,
  and a refusal by its hard limit degrades a pass, never the frame: a window presents.
- Vertex and fragment stages only. GLES 3.0 and WebGL2 have no sample shading (wgpu sets
  `DownlevelFlags::MULTISAMPLED_SHADING` only for GLES 3.2 or `OES_sample_variables`,
  `wgpu-hal/src/gles/adapter.rs:437`) and WebGL2 cannot sample a multisample texture
  (gfx-rs/wgpu#2117, #5263).
- A partial frame touches the pixels of its rects, not the target.
- No pipeline is built on a frame once a format is warmed (ADR-0456), and its key space stays
  closed.
- CPU time per frame does not grow with the number of paths that move.
- One place decides each pass's sample count, from what that pass draws.
- One route per primitive: the replaced tile leaves with every user and document.
- What other frameworks record for multisampling is on the checklist: a large target on a
  low-bandwidth GPU (flutter/flutter#197444, a 4K regression on a GT 730 whose cause the issue
  does not establish), a four-sample attachment allocated only to keep its resolve (#198455),
  thin lines drawn jagged and too heavy (#138682, #188590), and Graphite avoiding MSAA on older
  integrated GPUs and, for its "high memory overhead", on non-tiling GPUs (*Introducing Skia
  Graphite*).

## Considered options

1. Four-sample MSAA on every 2D content target, resolved into its single-sample image
   (Impeller; built at `045982d477`).
2. Four samples on every target of a frame that draws any path.
3. A CPU coverage-mask atlas: paths rasterised to A8 on the CPU and drawn as textured quads
   (Graphite's fallback).
4. Sparse strips: strip coverage on the CPU, filled by vertex and fragment shaders (Vello
   hybrid).
5. An edge fringe at tessellation: a one-pixel ring whose coverage falls from 1 to 0.
6. Keep the 2x supersampled tile and widen what it takes.
7. Option 1, 8 or 9 with the clip applied per sample through a stencil attachment instead of the
   analytic mask (Impeller and Skia Ganesh under MSAA).
8. Four samples on each content target whose record holds a tessellated edge, its samples stored
   at each break and loaded when the target resumes.
9. Four samples on each pass that draws tessellated geometry; the samples are discarded when the
   pass ends, after it resolves into the target's image, and a later four-sample pass on the same
   target is seeded from that image (Graphite's render pass rule).
10. Option 9 with each four-sample pass bounded to the device bounds of its tessellated draws.

## Decision

Chosen option: 9, with ADR-0102's clip mask kept (option 7 rejected). Per-sample
fixed-function blending gives coverage in all 29 modes through the blend states the engine has,
with no CPU work and no pass per Porter-Duff path, at the one sample count every wgpu backend
guarantees ("The lowest supported level in GLE3.0/WebGL2 is 4X",
`wgpu-hal/src/gles/adapter.rs:1202`). Graphite marks a pass multisampled when a draw in it
requires it (`Renderer.h:312`, `DrawList.cpp:88`, `RenderPassDesc.cpp:73`) and gives that pass a
multisample colour attachment that loads nothing and stores nothing, with the single-sample
target as its resolve attachment, loaded when the pass loads (`RenderPassDesc.cpp:81-92`).
Because no sample outlives its pass, the single-sample image is a target's whole state between
passes: any pass may read or write it, the attachment is transient on every backend, and one
attachment of a size serves every pass of that size in turn.

### §1 A pipeline is found by its key and its pass's count

`PipelineKey` holds the draw's family and blend and no sample count, so the key a recording
stores (`TessellatedBatch::pipeline_key`, and the keys a cached chunk carries between frames)
fits a pass at either count, and two batches that differ only in the pass they land in merge.
`Samples` stays a `pub(crate) enum Samples { One, Four }` whose `count()` fills
`wgpu::MultisampleState::count`. The pass handle carries its count, and replay looks a pipeline
up with the key and the count of the pass it is set on:

```rust
// crates/flui-engine/src/frame/encoder.rs
impl CountedPass<'_> {
    /// The count `RenderTarget::begin_pass` gave this pass (§3).
    pub(crate) fn samples(&self) -> Samples;
}

// crates/flui-engine/src/pipelines/variants.rs
pub(crate) struct PipelineKey { bits: u32, blend_mode: BlendMode } // no count
impl PipelineVariants {
    pub(crate) fn get(&self, key: PipelineKey, samples: Samples) -> Option<&wgpu::RenderPipeline>;
}
```

A pipeline set on a pass therefore has that pass's count, and a draw cannot be keyed at another.
The families split into two closed sets:

- Built at both counts: the pipelines a segment's runs bind, one per `DrawRun` kind (`Rect`,
  `EllipticalRect`, `Arc`, `Shadow`, the three gradients and their meshes, `Tess`,
  `ResidentMesh`, `CachedImage`, `ExternalImage`, `Glyph`, `PlacedGlyph`, `GradientGlyph`) under the modes each kind is
  drawn in directly, and the isolations of a path and of a gradient, whose shape has an edge or has none
  (§4).
- Built at `Four` only, the seeding draw and the empty draw of §3. At `One` only, every other family: the early-Z
  families (early-Z admits no four-sample pass, §3), the composites a pass of their own draws
  (the portable isolation's composite, the backdrop composite, the picture of a 3D scene that is turned or lies
  between pixels), the fills of images and programs, which draw in a pass of one sample beside
  other runs ([ADR-0524](ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)),
  the filter passes, the clip mask, the mipmap
  and blit pipelines, and the path shadow's silhouette and blur.

The likely list of the warm-up holds no `Four` pipeline (ADR-0513 §4). The `Four` twins of what it holds
head the rest of the key space, and the other `Four` pipelines follow their `One` twins there (ADR-0456
§6). A window's first frame that draws a four-sample pass before the warm-up reaches its pipelines builds
them, and `RasterCounters::pipeline_builds` counts them, as
for every deferred pipeline. The multisample variants of the shape pipeline are the families
above at a second count and no other variant.

### §2 A content target

A content target is an attachment that drawn content lands in: the frame's root (the candidate
of a retained plan, the surface texture of a direct one), an `OpacityLayer` or `SaveLayer`
offscreen, a `Filter`'s content offscreen, the pair of the portable
isolation (§4), a damage rect of a partial frame (§3) and the live 2D surface of a
3D scene. It is a single-sample image, its texture when it has one (a target given as a view only
has none), and an attachment origin. Readers (a backdrop copy, a copy a blend reads, the portable isolation, a
filter, the presentation blit) read that image. A multisample attachment exists only inside a
pass (§3) and has no usage other than `RENDER_ATTACHMENT` and `TRANSIENT_ATTACHMENT`, so wgpu
refuses a bind group or a copy that names it and a pass that loads or stores it
(`wgpu-core/src/device/resource.rs:1979-1988`, `command/render.rs:824-828`).

A pass draws at `Four` only if the target's working format's `TextureFormatFeatures` carry
`MULTISAMPLE_X4` and `MULTISAMPLE_RESOLVE`. `Rgba8Unorm` and `Bgra8Unorm` carry both on every
backend wgpu runs (`wgpu-hal/src/gles/adapter.rs:1195-1206` for GLES; WebGPU guarantees both). A
wider working format without them keeps ADR-0256's selection unchanged and draws its passes at
`One` (§3's downgrade), so HDR content on such an adapter keeps its range and loses path
coverage rather than the reverse.

### §3 Which passes draw at four samples, and their attachments

**The count.** A pass draws at `Four` when the runs it draws include tessellated geometry: a
`DrawRun::Tess` run with a non-empty batch, or a gradient run that carries a mesh
(`GradientRun::mesh`). That covers path fills and strokes, dashes, hairlines, the closed-form
shapes `shapes.rs` tessellates and `draw_vertices` meshes (`record/batches/paths.rs`, which
records them as `Tess` runs through `submit_transformed_geometry`), without a list to keep. A
pass whose runs hold none draws at `One`, as at `3fbc92e64b`. The count is read from the runs the
pass replays, so a chunk spliced from the recording cache (`record/cache/splice.rs`, which pushes
its tessellated batches through `DrawSegment::push_tess_batch`) and a layer reintegrated into its
parent count as the recording that made them did.

Every pass on a content target opens through one function, which decides its count:

```rust
// crates/flui-engine/src/frame/sample_pass.rs
pub(crate) struct PassGpu<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) pipelines: &'a mut PipelineSet,
    pub(crate) resources: &'a mut GpuResources,
}

impl RenderTarget<'_> {
    /// Opens a pass on this target. `edges` says whether the runs it will
    /// draw hold tessellated geometry; the count follows from it, the format,
    /// the seed source and the attachment cache, and `GpuWork` counts it.
    /// An error is the prepared budget's refusal of a seed scratch.
    pub(crate) fn begin_pass<'e>(
        &self,
        encoder: &'e mut FrameEncoder,
        gpu: PassGpu<'_>,
        label: &str,
        edges: TessellatedEdges,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<CountedPass<'e>>;
}
```

Replay calls it wherever it opens a pass on a content target, a pass inside a segment included
(the isolation's composite, a filtered cached image), with the runs that pass draws until replay
closes it, so
the count belongs to the pass and no plan made earlier can disagree with it. A pass that bypassed
it would draw at `One` with valid pipelines (§1) and aliased edges, which the readback tables
show.

**Downgrade.** A pass whose runs hold tessellated geometry draws at `One`, its edges aliased as
at `3fbc92e64b`, when the target's format lacks the flags of §2, when it would be seeded (below)
and the target has no copy source (a view-only target, `FramePainter::render_to_view`, or a
texture without `COPY_SRC`), or when the memory ledger's hard limit refuses its attachment
(below).
`GpuWork` gains `sample_downgrades`, the passes downgraded in a frame, and each downgrade emits a
`debug` event naming its reason.

**Load, store, resolve.** A `Four` pass's attachment loads `Clear` and stores `Discard`, and the
pass resolves into the target's image at its end. A `One` pass attaches the image, loading it
(or clearing it when it is the target's first pass) and storing it. A `Four` pass that is not
the first on its target is seeded: the image is copied into a single-sample scratch from the
texture pool and drawn into the cleared attachment by a full-attachment quad, one copy and one
draw (`frame/sample_pass.rs`).
An edge drawn before a break therefore keeps its resolved coverage and loses its samples, so a
later draw that meets it blends against the average, as at one sample. Every `Four` pass holds a
draw, so no pass resolves without one (gfx-rs/wgpu#11415): a seeded pass holds the seeding draw,
and a pass that clears and whose runs drew nothing (each batch's scissor outside the attachment)
ends with a draw of a degenerate triangle through a pipeline that writes no colour, which
`CountedPass` issues when it is dropped.

**A partial frame.** A pass of a damage rect at `Four` takes an attachment of the rect's size,
rounded up to a multiple of 64 px, at the rect's `AttachmentOrigin`, and resolves into a scratch
of the same size from the pool, whose rect is copied into the candidate when the pass ends. The
rect's first pass clears: its first draw is the frame's background clear over the whole rect, a
draw with blending off that writes the background's colour, alpha included (ADR-0469 §2, which
replaced `damage::begin_partial`'s opaque fill). A later `Four` pass of the rect is seeded from the candidate's rect. The candidate is
the rect's image, so a reader inside the rect, a backdrop read across its border included, reads
the candidate: committed pixels outside the rect and this frame's inside it. A `One` pass of the
rect draws into the candidate under the rect's scissor, as today.

**The attachment cache.** `GpuResources` owns a `PassAttachments` cache
(`resources/pass_attachments.rs`), the owner of the attachments one pass alone touches: those of the
2D passes, early-Z's depth among them, and those of the 3D scenes (ADR-0542 §2). An entry is a
texture created with the usages `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT`
on every native adapter (wgpu ignores the second where it saves nothing, `wgpu-types/src/texture.rs:200`,
and validates its load and store everywhere) and in a browser whose WebGPU has the second (ADR-0542 §2), keyed by width,
height, format and sample count. A pass takes an
entry when it opens and gives it back when it ends, so passes of one size share one texture and a
frame holds one entry per size it draws at `Four`. The cache is a holder of the engine's memory
ledger
([ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)),
with no byte bound of its own:

- each entry is charged to the ledger when it is created, counted as width times height times
  bytes per pixel times its samples, pinned while a pass holds it and transient when idle;
- an entry no pass took for 120 of the ledger's draw ticks goes in the ledger's pass, and the
  ledger's one order evicts idle entries, least recently used first, when the budget needs room;
- the transient class goes on the idle release, when no window is shown and at either pressure
  level, so every idle entry goes then;
- the cache goes with the painter, so a device rebuild starts it empty, and a resize or a format
  change asks for another key and leaves the old entry to age out or be evicted for room.

An attachment the ledger's hard limit refuses downgrades its pass to `One` (ADR-0461 §4). The
seeding and resolve scratches are single-sample pool textures, which a pass asks for with its
attachments in one request and downgrades without
([ADR-0551](ADR-0551-what-four-samples-cost-a-pass-is-admitted-whole-and-a-refusal-costs-it-its-samples.md) §1).
The passes of a frame that seed from one target share one scratch and one admission.

**Memory.** A multisample attachment is 4x the bytes of its colour target: a 1920x1080
`Rgba8Unorm` target is 8,294,400 B and its attachment 33,177,600 B; at 3840x2160, 132,710,400 B,
and a 3840x2160 `Rgba16Float` attachment 265,420,800 B. Each counts toward the ledger's budget,
and the ledger refuses one only past its hard limit of four budgets with everything else it
holds (ADR-0461 §3), 1 GiB at the least, so both draw at `Four`, and a budget
an application sets low enough that the attachment passes the limit draws its passes at `One`.
Early-Z admits no segment
holding tessellated geometry (`is_drawn_among_occluders`, `replay/flush/early_z.rs`), so it never runs in a
`Four` pass, and its depth has one sample, as at `3fbc92e64b`. It comes from the cache like any other attachment,
and a segment whose depth the ledger refuses draws by the ordered route.

`GpuWork` gains `multisample_passes`, the passes drawn at `Four`, and `texture_creations`, the
textures the pool, the attachment cache and the retained target created for a frame. Both, like
`sample_downgrades`, are counts that sum across passes and frames, which is what
`GpuWork`'s `AddAssign` does (`flui-foundation/src/raster_counters.rs:77`). The code that mirrors
`GpuWork` by field names them: the `flui.frame` event of `flui-runtime`
(`ui_runtime/frame.rs`), and `flui-devtools`' timeline (`src/timeline.rs`) and telemetry reader
(`src/capture/telemetry.rs`); `flui-testing`'s `FrameReport` carries `RasterCounters` whole.

### §4 Every path draws in its target's pass

A path fill or stroke, and a closed-form shape that is tessellated, in any of the 14 Porter-Duff
modes, is tessellated into the current segment and drawn with `blend_state_for(mode)`; its pass
draws at four samples unless downgraded. The blend runs per sample and the resolve averages the
samples. Where the samples under a pixel held one colour `d` (no earlier edge in the pass crossed
the pixel), the result is `c * B(s, d) + (1 - c) * d` for the covered fraction `c`, which is the
coverage interpolation ADR-0103 asks of every mode; `Plus` saturates per sample before it. Where
an earlier edge drawn in the same pass crossed the pixel, each sample blends with its own
destination, so two paths drawn in one pass that meet at a fractional coordinate leave no
background seam. Across a break, the later path blends against the resolved average (§3), as at
one sample.

A segment closes after a tessellated draw whose mode is not `SrcOver`
(`add_tessellated_with_key` in `record/batches.rs`), and a `SrcOver` path does not close it. Two
draws in one mode whose batches merge form one `Tess` run, and a run under an antialiased clip
that takes the portable isolation (below) is isolated and composited once: two `Clear`s at half
coverage in one run would read 1/2 where they must read 1/4
(`coverage_blend_reads_back_as_specified`). The close gives each such draw a run, an isolation
and a composite of its own. The draw after it opens a later pass, which loads and is seeded at
four samples (§3). A segment that holds such a path takes the ordered route, since early-Z admits no
segment holding a `Tess` run (`replay/flush/early_z.rs`).

A path under an antialiased clip takes the route a direct shape under that clip takes (ADR-0102,
ADR-0103), whose clip coverage is per pixel, decided by `run_needs_portable`; this record moves
no route decision. Where the clip's coverage folds into alpha, the path draws in its target's
pass. Where it cannot (`Plus`, and the `Replacing` and `Masking` modes on a device without
`DUAL_SOURCE_BLENDING`), the portable isolation draws the path's geometry into its premultiplied
and coverage pair in a pass of its own (`isolation_pass` in `replay/flush/coverage.rs`), and its
composite writes the target at `One`. A shape whose edges lie between pixels is isolated at `Four`:
the pass draws on two transient attachments of the crop's size, colour and coverage, and resolves
each into its half of the pair, so the shape's edge has the levels it has in its target's pass and
the clip's edge keeps the mask's coverage. The three attachments, the stroke's depth
([ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md) §3)
among them, are admitted together. Where the format or the ledger's hard limit refuses them the
isolation draws at `One` and `GpuWork::sample_downgrades` counts it. What its target's pass gives no
four samples for its own sake is isolated at `One`: two triangles cut to pixels
(`TessEdges::OnPixels`), a box in a gradient, whose shader covers its edge, an image (§6) and a fill
by a shader (ADR-0524).

A path in one of the 15 advanced modes is a layer of that path alone (ADR-0429 §4), a content
target: its pass draws the path as under `SrcOver`, at `Four` by §3 where it is a mesh, then the backdrop copy and the quad every
advanced draw takes run at `One`, and its edges add nothing to them. "No pass per path" holds for
the 14 Porter-Duff modes, which is what the tile's five passes were spent on.

### §5 A tessellated stroke thinner than a pixel

An undashed, shaderless `SrcOver` line keeps its analytic quad (ADR-0425's Line row), at any
width. The rule here is for a stroke that tessellates (a path stroke, a dash, a line in another
mode or with a shader), at either count. Its device lengths are `len0 = |M (w, 0)|` and
`len1 = |M (0, w)|` for its width `w` and the linear part `M` of its transform, as Skia's
`DrawTreatAAStrokeAsHairline` computes them (`src/core/SkDraw.cpp:820-840`).

- In an `Absorbing`, `Saturating` or `Advanced` mode, a stroke with `len0 <= 1` and `len1 <= 1`
  is tessellated at the local width the tessellator gives a hairline, `1 / max_scale`
  (`record/tessellator.rs:504-506`), and its alpha is multiplied by `(len0 + len1) / 2`. Under a
  uniform scale and any rotation that is one device pixel at the stroke's device width of alpha,
  exact; under an anisotropic scale the stroke is one device pixel across the larger axis and
  thinner across the other, and its alpha is Skia's mean.
- A stroke with either length above one pixel is tessellated at its true width in every mode.
- In a `Replacing` or `Masking` mode, a scaled alpha would replace the destination with a
  fainter colour instead of covering less of it, and a widened stroke would clear or replace
  1/w times its weight. The stroke is tessellated at its true width and its coverage is the
  sample mask's. A stroke under about a quarter pixel can miss every sample of a pixel row
  (dropout), so it draws as a broken line along an axis and at its weight on average across
  angles.
- A width-0 hairline stays one device pixel at full alpha (ADR-0098 §6).
- The corners of a stroke drawn a pixel wide here or by a width of 0 are mitred up to a limit of `2 + limit * w`, `w` its
  own width in pixels (`within_miter_limit`), on tiles too: ADR-0455 §3.

Impeller floors an MSAA stroke at half a physical pixel to avoid dropout and scales its alpha
by `clamp(20 w, 0, 1)` below that (`stroke_path_geometry.cc:23-25`, `:568-596`), so the scale
saturates at 0.05 px and a 0.1 px line draws five times its weight; flutter/flutter#138682 and
#188590 record thin lines drawn jagged and too heavy.

### §6 Shapes keep their analytic coverage

Instanced shapes, analytic lines and glyphs keep computing coverage in the fragment shader, in a
pass at either count. Their quads reach 1.5 device px past the shape
(`fringe_device` in `shaders/rect_instanced.wgsl` and `shaders/rect_rounded_z.wgsl`), where the analytic
coverage is already 0. Every sample of a pixel whose coverage is above 0 lies inside the quad, so
the sample mask is full there and an edge is not smoothed twice. Alpha-to-coverage stays off: it
would quantise analytic coverage to five levels. The smooth sides of an image are covered the same way, and its
hard ones, those of an atlas sprite and of a paint without anti-aliasing, take the sample mask's coverage in a
`Four` pass
([ADR-0559](ADR-0559-a-picture-between-pixels-covers-its-sides-in-its-own-draw.md)).

### §7 What goes

- The tile: deleted at `045982d477` with `replay/ssaa.rs`, its pipelines, `DrawItem::SsaaPath`
  and its eligibility. Its names still left in comments and labels (`SsaaPathOp` in `painter.rs`
  and `painter/draw.rs`, `is_tile_safe_for_ssaa` and `is_ssaa_eligible` in
  `pipelines/variants.rs`, `record/batches/shapes.rs`, `record/command_ir.rs` and
  `tests/coverage_blend_readback.rs`, the `SSAA Tile Composite` labels of
  `pipelines/textures.rs` and `replay/flush.rs`) are rewritten to name what they describe now.
- The forms of option 1: the sample count in `PipelineKey`; `RenderTarget::intermediate` and
  `with_ops`, which store samples across a break; `TexturePool::acquire_msaa` and the pool's
  `sample_count` and `transient` key fields, whose attachments move to the cache of §3; the
  multisample transients the frame graph acquires (`graph/transient.rs`); the four-sample early-Z
  depth attachment; the clear of a view-only target asked to load (`painter.rs:727`), which draws
  at `One` with its load instead.
- `effective_stroke_paint`'s mean-scale rule, which §5 replaces.

### Consequences

- Good, because every tessellated fill, stroke, dash, hairline, shape and mesh edge has coverage
  in all 29 modes, under a clip too, the seven the tile refused included.
- Good, because a pass without tessellated geometry, and every frame without a path, allocates,
  binds and draws what it did at `3fbc92e64b`.
- Good, because a Porter-Duff path costs no pass and no texture: a frame of N such paths among
  other content draws them in its content passes instead of 5N tile passes and up to N + 1
  segment passes.
- Good, because no sample outlives its pass: every multisample attachment is transient, which a
  tile-based GPU keeps in tile memory, no break stores or reloads 4x the target's bytes, and the
  attachments have one owner, one key and one bound, whatever frames, windows or partial frames
  draw in between.
- Good, because the CPU does no rasterisation: a moving path costs the tessellation it costs now.
- Good, because a pass the format, the seed source or the cache cannot serve at four samples
  still draws, at one, and says so in `GpuWork::sample_downgrades`.
- Bad, because a pass that holds one small path writes four samples over its whole target and
  resolves: a 16x16 icon in a 3840x2160 root's pass costs a 132,710,400 B transient attachment
  and its resolve, which a GPU without tile memory pays in bandwidth. The Confirmation bounds it.
- Bad, because a four-sample pass after a break pays a copy of its target and a seeding draw, and
  an edge drawn before the break loses its samples, so a path that meets it blends against the
  average there.
- Bad, because a path in a mode other than `SrcOver` ends its segment (§4), so a path drawn after
  it opens a seeded pass and pays that copy and draw.
- Bad, because an isolated shape with edges takes a second four-sample attachment, one byte a sample,
  and each isolation pipeline of a mesh is built at a second count.
- Bad, because a segment that gains a path drawn from triangles leaves early-Z for the ordered route, so its
  opaque rectangles lose Hi-Z rejection; the perf scenario counts its draws.
- Bad, because the warm-up builds the segment families at two counts, and a window's first frame
  that draws a path before the warm-up reaches the `Four` pipelines builds them on the frame,
  until task T2 lands.
- Bad, because a geometric edge has five levels of coverage, as the 2x tile had; near-horizontal
  edges step where the analytic shapes do not. Graphite falls back to a CPU atlas where it
  avoids MSAA; FLUI's fallback is one sample.
- Bad, because a window whose attachment the ledger's hard limit refuses draws its paths aliased,
  and two windows whose attachments together pass the memory budget create one again on every
  switch between them; `texture_creations` counts it.
- Bad, because a `Replacing` or `Masking` stroke under a quarter pixel drops out along an axis.
- Bad, because where a translucent stroke's triangles overlap (the inner side of a sharp join, a
  stroke that crosses itself) the overlap is blended twice, at four samples as at one.
- Neutral, because every golden frame with a tessellated edge differs from `3fbc92e64b`'s, and a
  rotated image in a pass with a path gains edge coverage: each re-blessed golden is the aliased
  edge it replaces, and the code change says so for each.

### Confirmation

- The compiler: `PipelineKey` has no sample count, and a pipeline is looked up with the
  `Samples` of the `CountedPass` it is set on (§1).
- wgpu's validation, on every adapter CI runs: a multisample attachment has only
  `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT`, so a load, a store, a bind or a copy of it fails
  every readback test that reaches it, and a pipeline whose count differs from its pass's fails
  the same way.
- A perf target `crates/flui-engine/tests/perf.rs` with `flui_testing::perf::Baselines` files in
  `crates/flui-engine/perf/baseline/`: `path_free_frame`, a frame of rects, text, images, layers
  and a filter, full and partial, whose baseline holds its render passes, draws, texture copies
  and texture creations as `3fbc92e64b` counts them and `multisample_passes` 0; and
  `path_heavy_frame` (200 icon fills under 256 px², 50 large concave fills, 200 strokes from 0.5
  to 3 px, dashes, a layer and a backdrop filter), whose baseline holds the same counts,
  `multisample_passes` and `sample_downgrades`.
- Before the code change merges, it measures a `path_scene` group of
  `crates/flui-engine/benches/render_throughput.rs` at `3fbc92e64b` (the tile), at `045982d477`
  (option 1) and at its own head: a dense frame (the perf scenario's content) and a sparse one
  (text and rects with one 16x16 path icon), full and partial, at 1920x1080 and 3840x2160 in
  `Rgba8Unorm`, through a retained target, on lavapipe and on a Direct3D 12 GPU without tile
  memory, and writes the table into its pull request. Every run of the head reports
  `sample_downgrades` 0 and `multisample_passes` above 0. It merges if the dense frame is no
  slower than the tile on either device and the sparse frame's GPU time on the Direct3D 12 GPU
  exceeds the tile's by at most 0.25 ms at 1920x1080 and 1 ms at 3840x2160. If it misses, it
  does not merge, and a record that supersedes this one weighs options 10 and 3 and rewrites the
  headers that name this record. The bench group stays, so the measurement can run again.
  Measured at `67753e31a0` on Windows 11 under Direct3D 12 with an NVIDIA GeForce RTX 3070 Ti
  (driver `32.0.16.1088`, `transient_saves_memory: false`), CPU encode plus GPU submit and wait,
  Criterion 100 samples, median with its 95% CI; the `pathless` frame is the sparse one without
  its icon:

  | Frame | 1920x1080 | 3840x2160 |
  |---|---|---|
  | `dense` | 598 us (582 to 617 us) | 665 us (649 to 684 us) |
  | `sparse` | 255 us (250 to 260 us) | 379 us (372 to 386 us) |
  | `pathless` | 187 us (181 to 193 us) | 198 us (193 to 203 us) |

  On an Intel UHD Graphics 770 (20 samples) the sparse frame takes 1.77 ms and 4.99 ms and the
  pathless one 0.37 ms and 0.46 ms: one 16x16 icon costs a full frame that loads its target up to
  1.4 ms and 4.5 ms there. A tile frame costs at least the pathless one, so these are upper bounds
  of what the pass costs the sparse frame over the tile: they hold its bar on the RTX 3070 Ti and
  do not settle it on the UHD Graphics 770, for which [ADR-0482](ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)
  bounds the pass to its edges and records the bar held. The dense frame's bar
  is not checked: the `3fbc92e64b` and `045982d477` baselines and lavapipe were not run.
- `path_edges_match_the_coverage_oracle` in `crates/flui-engine/src/tests/path_coverage_readback.rs`:
  a 6x6 px fill, a 300 px fill rotated 17°, a self-intersecting star under even-odd and nonzero,
  strokes 0.25, 0.5, 1 and 3 px wide at 0°, 17° and 45° in `SrcOver` with a shader (so they
  tessellate), in `Src`, `Plus`, `DstIn` and `Darken`, a dash and a hairline. Every edge run of
  a 17° edge holds the three fractional levels 1/4, 1/2 and 3/4, which two samples cannot
  produce; the mean error against the 8x8 oracle of `src/tests/aa_oracle.rs` is at most 1/8; a
  thin `SrcOver`, `Plus` or `Darken` stroke's summed alpha across its width is within 1/8 of its
  device width; a 0.25 px `Src` or `DstIn` stroke at 17° covers its width within 1/4 summed along
  32 px. Under a (1, 3) scale: a 0.5 px stroke (lengths 0.5 and 1.5, not thin) sums within 1/8 of
  1.5 horizontally and of 0.5 vertically; a 0.25 px stroke (lengths 0.25 and 0.75, thin) sums
  within 1/8 of 0.5 horizontally and of 1/6 vertically, §5's own numbers.
- `every_blend_mode_covers_a_path_edge`, the 29 modes in the same module, each without a clip and
  under a rounded clip, on the device and on `HeadlessRenderer::without_dual_source_blending`
  (`headless.rs:143`): a path over a two-colour backdrop, its edge pixels matched to
  `Color::blend` interpolated by the oracle's coverage, within the same tolerance. The `Plus` rows
  use a source and backdrop whose red channels sum above 1, in the target's pass and through the
  isolation, so clamping before and after coverage give different pixels.
- `an_isolated_edge_is_as_smooth_as_one_in_a_shared_pass` in
  `crates/flui-engine/src/tests/coverage_blend_readback.rs`: a fill and a stroke in a colour and in a
  gradient, under `Src`, `Clear`, `SrcOut` and `Plus`, with and without a clip mask, on a device with
  dual-source blending and on one without, are within 2/255 of the same shape in its target's pass;
  `an_isolated_stroke_the_ledger_refuses_four_samples_draws_at_one` holds the downgrade.
- `paths_that_say_they_share_an_edge_leave_no_seam`: two paths drawn in one pass, in `SrcOver` and
  in `Src` with dual-source, whose paints set `Paint::shares_edges` (ADR-0512 §5) and which share
  a fractional edge, read back the fill colour along it.
- `every_run_kind_draws_in_a_four_sample_pass`: for each `DrawRun` kind, matched with no wildcard
  arm so a new kind fails to compile until it has a row, a frame draws one draw of that kind in
  the pass of a path and again with no path. Both present; the second reports
  `multisample_passes` 0; the analytic kinds' pixels, their edges included, equal between the two
  within 1/255 (§6: not smoothed twice). A frame whose segment
  takes early-Z beside a segment holding a path presents too, its early-Z pass at `One`.
- `a_frames_paths_draw_in_its_content_pass`: for each of the 14 Porter-Duff modes,
  `GpuWork::render_passes` of a frame of one large path and of 100 large fills and strokes among
  rects are equal, and `GpuWork::texture_creations` of the second warm frame is 0.
- `a_pass_after_a_break_is_seeded_from_its_image`: a path, an advanced blend, then a second path
  in a later segment over the first; the frame reports one seeding copy, the advanced blend's
  pixels survive the second pass's resolve, and the pixels equal a reference drawn without the
  break except within one pixel of the first path's edge where the second meets it.
- `a_cached_chunk_draws_its_paths_at_four_samples`: a frame that records a chunk holding a path
  and the next frame that replays it from the recording cache report the same
  `multisample_passes` and equal pixels, and so does a layer reintegrated into its parent.
- `a_loaded_root_keeps_its_pixels`: a `render_to_texture` over a texture holding a pattern, with
  a path drawn over part of it, keeps the pattern outside the path byte for byte; the same frame
  through `render_to_view` keeps the pattern too, draws at one sample and reports one downgrade.
- `a_partial_frame_keeps_the_pixels_outside_its_rects`: a path crossing a damage rect's border
  and a backdrop blur whose kernel crosses it; pixels outside the rect equal the committed frame
  byte for byte, pixels inside equal a full frame's.
- `a_refused_attachment_draws_at_one_sample`: a 3840x2160 `Rgba16Float` root with a path, under
  a budget whose hard limit its attachment passes, presents, reports a downgrade, and its next
  frame does the same without a retry.
- `a_format_without_four_samples_draws_at_one_sample`: a working format whose features lack
  `MULTISAMPLE_RESOLVE` draws a path frame at one sample and reports one downgrade per pass that
  holds a path.
- `pass_attachments_are_shared_aged_and_bounded`, in `resources/pass_attachments.rs`: two
  passes of one size take one texture; another format takes another; each entry is charged to
  the memory ledger; an entry unused for 120 draw ticks goes; a reclaim at `Moderate` and the
  transient reclaim leave none; two windows of different sizes that alternate create nothing
  after their first frames.
- ADR-0456's `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` and
  `a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for`
  (`gpu_context/warm_up_tests.rs`), with path-free and path frames in every mode added to
  `every_cache_scene`: `RasterCounters::pipeline_builds` stays 0, and
  `building_every_deferred_pipeline_leaves_none_to_build` (`pipelines/deferred.rs`) holds the
  list's new length. `crates/flui-engine/tests/warm_frame_allocations.rs` holds a warm path frame,
  full and partial, at 0 allocations.
- Rows of `crates/flui-native/platform-parity.toml`: the readback tables on Metal, a Vulkan
  device, GLES 3.0 and WebGL2, and the transient attachment's memory on a tile-based GPU (Metal on
  iOS, a mobile Vulkan driver).

## Pros and cons of the options

### 1. Four samples on every content target

- Good, because per-sample fixed-function blending gives coverage to every Porter-Duff mode,
  `Replacing` and `Masking` included, with the blend states the engine has.
- Good, because one count per family keeps the key space as it is, and Flutter draws this way:
  "On desktop and mobile 4x MSAA is used for all rendering calls" (*Anti-aliasing*).
- Bad, because every target pays 4x its colour bytes and a resolve in frames that draw no path,
  on the non-tiling GPUs where Graphite avoids MSAA for its memory; a 4K HDR window's root alone
  nearly fills the 256 MiB budget, and with no lower count to fall to, a refusal fails the frame.
- Bad, because its samples are stored across breaks, so the attachment cannot be transient.

### 2. Four samples on every target of a frame that draws a path

- Good, because a path-free frame pays nothing.
- Bad, because one path anywhere puts every target and every pass of the frame at four samples,
  its path-free offscreens included, and stores samples across breaks as option 1 does.

### 3. A CPU coverage-mask atlas

- Good, because coverage is exact to 256 levels, thin strokes and fill rules included, the
  target keeps one sample, and GLES 3.0 and WebGL2 sample an A8 atlas.
- Bad, because a path is rasterised on the CPU each time its geometry or transform changes, so
  an animated path is rasterised every frame and uploaded, and the atlas needs a bound and an
  eviction.
- Bad, because coverage lands in alpha: a `Replacing` or `Masking` path needs the second blend
  source, or on a device without it the isolation scratch of ADR-0103, a pass per path.
- Bad, because it adds a CPU rasteriser dependency, and Graphite keeps it as the fallback where
  MSAA is too slow, not as its first route.

### 4. Sparse strips

- Good, because coverage is analytic and exact, and the GPU part runs on vertex and fragment
  shaders.
- Bad, because strips are built on the CPU for each path each frame; a page painted by Blitz
  took about 110 ms with Vello hybrid against about 6 ms with Skia (linebender/vello#1380), and
  its browser test matrix is open (linebender/vello#1027).
- Bad, because coverage lands in alpha, as in option 3, and it brings a new renderer's
  dependency tree.

### 5. An edge fringe at tessellation

- Good, because it draws in one pass, at one sample, with no new target.
- Bad, because a fringe overlaps the interior of a self-intersecting or concave outline, spikes
  at sharp corners, and miscounts coverage on a shape thinner than itself; Lyon leaves
  antialiasing to its caller (nical/lyon#185), so the outline walk and its device-space normals
  are FLUI's to write.
- Bad, because coverage lands in alpha, as in option 3.

### 6. Keep the tile and widen it

- Good, because it was built and pinned by tests.
- Bad, because it costs five passes and two textures a path and breaks the segment around it.
- Bad, because its transparent padding destroys the destination in seven modes, which it
  refuses; taking them needs an independent coverage plane and a backdrop read a path, more
  passes again, and strokes and small fills stay outside it.

### 7. The clip per sample

- Good, because a clip written into a stencil attachment at four samples gives the clip's edge
  four-sample coverage in every mode, and no draw needs the second blend source or the
  isolation scratch.
- Bad, because it replaces ADR-0102's analytic mask, whose coverage is exact, with five levels at
  the clip's edge, and every rounded or path clip of every content (rects, text, images) loses
  that precision, not only paths; under option 9 a clip in a `One` pass would need the mask
  anyway.
- Bad, because every clipped pass gains a four-sample stencil attachment (another 4x its colour
  bytes at `Depth24PlusStencil8`), a clip change costs a stencil-write pass or draw, and nested
  clips need stencil reference counting the engine does not have.
- Neutral, because the isolation it would remove runs only for `Plus` and, without dual-source
  blending, the seven `Replacing` and `Masking` modes under an antialiased clip.

### 8. Four samples on each target whose record holds a tessellated edge, stored across breaks

- Good, because path-free targets keep one sample, and a path drawn after a break keeps the
  samples of an edge drawn before it.
- Bad, because a break writes and reads 4x the target's bytes (265 MB at 3840x2160 in
  `Rgba8Unorm`) whether or not the resumed pass draws a path, and a stored attachment cannot be
  transient: the cost Graphite cites for avoiding MSAA on non-tiling GPUs.
- Bad, because samples that outlive a pass need a holder across frames and windows, and every
  pass that writes the image from a reader's result must flatten them first; each is state with
  its own rules beside the image.
- Bad, because one small path puts every pass of its target at four samples.
- Bad, because the mark is set when a draw is recorded, so content replayed from the recording
  cache or reintegrated from a layer reaches its target unmarked unless every such path marks too.

### 9. Four samples on each pass that draws tessellated geometry, discarded at its end

- Good, because it has option 1's coverage in all 29 modes where a path is drawn, and every pass
  without one keeps `3fbc92e64b`'s passes, bytes and pipelines.
- Good, because Graphite takes this rule: a pass is multisampled when a draw in it requires it,
  its multisample attachment stores nothing, and the single-sample target is loaded into it when
  the pass resumes (`DrawList.cpp:88`, `RenderPassDesc.cpp:73`, `:81-92`), with MSAA one of
  several path strategies (`Device.cpp:473-489`).
- Good, because the image is a target's whole state between passes: every attachment is
  transient, readers and composites need no rule about samples, and the attachments need no
  holder beyond a cache.
- Good, because the count is read from the pass's own runs, which every way a recording reaches
  replay keeps.
- Bad, because a four-sample pass after a break pays a copy of its target and a seeding draw
  (wgpu has no load from the resolve attachment, which Dawn and Vulkan offer), and a path that
  meets an edge drawn before the break blends against its average.
- Bad, because one small path costs its pass a whole-target attachment and resolve.
- Bad, because the segment families are built at two counts (§1).

### 10. Option 9 bounded to the bounds of a pass's tessellated draws

- Good, because a small path costs an attachment of its bounds, not of the target.
- Bad, because the pass's other draws must still land outside those bounds: the segment is drawn
  twice, at one sample over the target and at four over the bounds seeded from the pixels before
  it, with two copies and every run encoded twice, and paths spread over the target degenerate to
  option 9 with that extra work.
- Bad, because it needs a threshold between the two forms and a test of each. The sparse-frame
  bar of the Confirmation decides whether that cost is owed.

## More information

- What is not measured: the frame time of the dense and sparse scenes on lavapipe, and on a
  hardware driver at `3fbc92e64b` and `045982d477`; the start-up time of the
  longer deferred list; the cost of a seeding copy and draw on a tile-based GPU; the saving of
  `TRANSIENT_ATTACHMENT` on Metal and a mobile Vulkan driver; WebGL2 and GLES 3.0 runs. The
  Confirmation's measurement, tests and parity rows produce them.
- wgpu 31.0.1: GLES reports 2x and 4x for every renderable colour format below eight samples
  (`wgpu-hal/src/gles/adapter.rs:1195-1206`) and resolves through its `ResolveAttachment`
  command (`wgpu-hal/src/gles/queue.rs`); `TRANSIENT_ATTACHMENT` admits only
  `RENDER_ATTACHMENT` beside it, requires a cleared load and a discarded store, cannot be a
  resolve target, and does nothing on platforms that gain nothing from it
  (`wgpu-types/src/texture.rs:197-206`, `wgpu-core/src/command/render.rs:824-828`, `:1646-1653`);
  `AdapterInfo::transient_saves_memory` says whether it saves memory
  (`wgpu-types/src/adapter.rs:216`).
- Open wgpu defects on the GL path: gfx-rs/wgpu#5263 (a four-sample texture with
  `TEXTURE_BINDING` on WebGL2), #2117 (GL multisample textures that are not render targets),
  #11415 (WebGL2 resolve of `Bgra8Unorm` in a pass without draws), which §3 avoids by giving every
  four-sample pass a draw.
- Impeller allocates a four-sample colour and depth-stencil target only to keep its resolve when
  it flips a pass (flutter/flutter#198455); here a pass without tessellated geometry takes no
  multisample attachment, and early-Z's depth attachment has one sample.
- Skia: `DrawTreatAAStrokeAsHairline` treats a stroke whose two mapped lengths are both at most
  one pixel as a hairline whose coverage is their mean (`src/core/SkDraw.cpp:820-840`). Graphite
  uses MSAA where it can, and on older integrated GPUs and on non-tiling GPUs, for speed and
  memory, rasterises those paths on the CPU into an atlas (*Introducing Skia Graphite*,
  2025-07-08).
