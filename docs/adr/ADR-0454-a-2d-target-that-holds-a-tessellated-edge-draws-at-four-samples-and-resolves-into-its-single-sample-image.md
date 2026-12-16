# ADR-0454: A 2D target that holds a tessellated edge draws at four samples and resolves into its single-sample image

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md), its sentences
  on the SSAA tile only (SSAA `Plus` resolving an independent geometry plane, the tile skipped
  before admission, SSAA destinations carrying their backing textures); the portable isolation of
  a direct primitive stays, and §4 gives its geometry the target's sample count. The parts of
  [ADR-0057](ADR-0057-coverage-correct-blending-is-capability-gated.md),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  and [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  that name the SSAA tile, and the sentence of
  [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md) that
  counts its key space as kinds times blend modes (§1 adds the sample count); each lists this
  record in its own header
- **Related:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md) (a view-only
  target draws what does not read its destination, §3),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (its option 5, memoryless attachments, is built here for the multisample attachments),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) (a clip mask's coverage),
  [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 (a hairline is one device pixel),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (its Line row: an analytic line),
  [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (the early-Z depth attachment takes the target's sample count),
  [ADR-0404](ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md) (WebGL2 is a
  target)
- **Sources:** `gfx-rs/wgpu@v31.0.1` `wgpu-hal/src/gles/adapter.rs:437`, `:1195-1206`,
  `wgpu-types/src/texture.rs:197-206`, `wgpu-types/src/adapter.rs:216`;
  `google/skia@673110b26e6def7cd6194884158a2fa6868245c0` `src/core/SkDraw.cpp:820-840`,
  `src/gpu/graphite/Renderer.h:312`, `src/gpu/graphite/DrawList.cpp:88`,
  `src/gpu/graphite/RenderPassDesc.cpp:73`, `src/gpu/graphite/Device.cpp:473-489`;
  `flutter/engine@871d4811d1eff8a4c6c1bc69d858684a7623cd2e impeller/entity/geometry/stroke_path_geometry.cc:23-25`,
  `:568-596`; [Flutter, *Anti-aliasing*](https://docs.flutter.dev/perf/antialiasing);
  [*Introducing Skia Graphite*](https://blog.google/chromium/introducing-skia-graphite-chromes/)
  (2025-07-08); linebender/vello#1380; flutter/flutter#197444, #198455, #138682, #188590

## Context and problem statement

`flui-engine` antialiases an instanced shape analytically and a large path through a
supersampled tile, and leaves every other path edge aliased. At `a7bc3b3989`, paths from
`crates/flui-engine/src/`:

| Fact | Where |
|---|---|
| Rect, rounded rect, oval and superellipse instances compute coverage in the fragment shader over a quad dilated 1.5 device px past the shape; an undashed, shaderless `SrcOver` line is an analytic quad too. An image quad filters its texels and computes no coverage at its edge | `shaders/rect_instanced.wgsl:86-113`, `try_draw_sdf_line` in `record/batches/shapes.rs`, `shaders/texture_instanced.wgsl` |
| A path fill whose bounds cover at least 256 device px² in an `Absorbing`, `Saturating` or `Advanced` mode becomes a `DrawItem::SsaaPath`: a 2x tile, a box downsample and a composite, five render passes and two textures a path | `record/batches/paths.rs:888-917`, `pipelines/variants.rs:379-412`, `replay/ssaa.rs` |
| The seven `Replacing` and `Masking` modes (Clear, Src, SrcIn, SrcOut, Modulate, DstIn, DstAtop), every fill under 256 px², every tessellated stroke, dash and hairline, and the non-`SrcOver` closed-form shapes `shapes.rs` tessellates draw at one sample | `record/batches/paths.rs:902-905`, `record/batches/shapes.rs:246-290`, `record/command_ir.rs:975-980` |
| A tessellated draw in any mode other than `SrcOver` closes its segment; a segment replays its runs in recorded order, and early-Z admits only `SrcOver` runs | `record/batches.rs:405-408`, `replay/flush/ordered.rs:1-4`, `replay/flush/early_z.rs:495` |
| Under an antialiased clip, a draw whose coverage cannot fold into alpha (`Plus` on every device, the `Replacing` and `Masking` modes without `DUAL_SOURCE_BLENDING`) is drawn into a single-sample premultiplied and coverage scratch and composited. Replay decides this from the device (`needs_portable(device, mode)`); nothing under `record/` or `graph/` reads the device's features | `pipelines/variants.rs:255-288`, `replay/flush/coverage.rs:23`, `:197-225`, `:396-421` |
| `PipelineKey::MSAA_4X` and `MSAA_8X` are read by `msaa_samples()` and set by no 2D path; the 3D scene's attachment is the one four-sample target | `pipelines/variants.rs:43-44`, `:89`; `scene3d/pbr.rs:214` |
| Each `DrawItem::Segment` begins a render pass on its target; replay also opens passes inside a segment (the portable isolation's composite, a filtered cached image, the destination's first clear) that the frame graph does not declare | `replay/flush.rs:432`, `replay/flush/coverage.rs`, `replay/flush.rs:661`, `graph/frame.rs` |
| An advanced blend composites into its target's image with `LoadOp::Load` | `filters/advanced_blend.rs` |
| `FramePainter::render_to_view` builds a view-only target, without its texture, and every flush loads it; ADR-0103 keeps a view-only target to draws that do not read the destination | `painter.rs`, `frame.rs` (`RenderTarget::view_only`) |
| A partial frame copies the committed image into a candidate and redraws each damage rect in a pass of its own, clearing inside the rect; the candidate is blitted to the swapchain | `frame/retained_target.rs:212-230`, `frame/damage.rs:175-192`, `frame/protocol.rs:424-520` |
| The texture pool matches a texture by width, height and format, creates it with one sample and `TEXTURE_BINDING`, counts its bytes as width times height times bytes per pixel, and keeps at most 64 MiB idle | `resources/texture_pool.rs:13`, `:238-260` |
| The prepared-resource budget is 256 MiB of GPU bytes; early-Z's depth attachment is reserved when it is created and reused from a two-entry cache without a charge | `device/domain.rs:49-55`, `replay/flush/early_z.rs:144` |

The engine runs on Vulkan, Metal, Direct3D 12, GLES 3.0 and WebGL2 with no compute shader,
storage buffer or indirect draw. Which route gives every tessellated fill and stroke edge, in
each of the 29 blend modes and under any clip, its coverage without a pass per path, on all
five, and costs nothing where no such edge is drawn?

## Decision drivers

- Every tessellated edge: fills of any size, strokes, dashes and hairlines, in the 14
  Porter-Duff and the 15 advanced modes, with and without an antialiased clip. A mode that
  changes pixels a transparent source covers (`Replacing`, `Masking`) gets coverage too, not an
  aliased exception.
- No render pass and no texture per path in a Porter-Duff mode: 0 extra passes a path (now 5),
  0 aliased edges in goldens of strokes, dashes, small fills and the 29 modes.
- A target that holds no tessellated edge costs what it costs now: no multisample attachment,
  the same passes, the same pipelines. A path scene's frame is no slower than with the tile on a
  GPU without tile memory, at 1920x1080 and 3840x2160.
- Every byte a frame holds for antialiasing is admitted against the prepared-resource budget on
  every frame it is held, and a refusal degrades the target, never the frame: a window presents.
- Vertex and fragment stages only. GLES 3.0 and WebGL2 have no sample shading (wgpu sets
  `DownlevelFlags::MULTISAMPLED_SHADING` only for GLES 3.2 or `OES_sample_variables`,
  `wgpu-hal/src/gles/adapter.rs:437`) and WebGL2 cannot sample a multisample texture
  (gfx-rs/wgpu#2117, #5263).
- A partial frame touches the pixels of its rects, not the target.
- No pipeline is built on a frame (ADR-0420), and its key space stays closed.
- CPU time per frame does not grow with the number of paths that move.
- One owner for each decision a pass depends on: what the graph declares is what replay opens.
- One route per primitive: the replaced tile leaves with every user and document.
- What other frameworks record for multisampling is on the checklist: a large target on a
  low-bandwidth GPU (flutter/flutter#197444, a 4K regression on a GT 730 whose cause the issue
  does not establish), a four-sample attachment allocated only to keep its resolve (#198455),
  thin lines drawn jagged and too heavy (#138682, #188590), and Graphite avoiding MSAA on older
  integrated GPUs and, for its "high memory overhead", on non-tiling GPUs (*Introducing Skia
  Graphite*).

## Considered options

1. Four-sample MSAA on every 2D content target, resolved into its single-sample image
   (Impeller).
2. Four samples only around tessellated draws: per segment pass, or per frame.
3. A CPU coverage-mask atlas: paths rasterised to A8 on the CPU and drawn as textured quads
   (Graphite's fallback).
4. Sparse strips: strip coverage on the CPU, filled by vertex and fragment shaders (Vello
   hybrid).
5. An edge fringe at tessellation: a one-pixel ring whose coverage falls from 1 to 0.
6. Keep the 2x supersampled tile and widen what it takes.
7. Option 1 or 8 with the clip applied per sample through a stencil attachment instead of the
   analytic mask (Impeller and Skia Ganesh under MSAA).
8. Four samples on each content target whose record holds a tessellated edge, one sample on the
   rest (Graphite's per-pass rule: a pass is multisampled when a draw in it requires it).

## Decision

Chosen option: 8, with ADR-0102's analytic clip mask kept (option 7 rejected). Per-sample
fixed-function blending gives coverage in all 29 modes through the blend states the engine has,
with no CPU work and no pass per Porter-Duff path, at the one sample count every wgpu backend
guarantees ("The lowest supported level in GLE3.0/WebGL2 is 4X",
`wgpu-hal/src/gles/adapter.rs:1202`). Unlike option 1, a target without a tessellated edge (most
filter and layer offscreens, every path-free frame) keeps today's single-sample route, so the
memory and bandwidth Graphite avoids on non-tiling GPUs are spent only where a path is drawn, and
a target whose attachment the budget refuses draws at one sample instead of failing its frame.

### §1 A pipeline's sample count is part of its key

`PipelineKey` loses the `MSAA_4X` and `MSAA_8X` bits and `msaa_samples()`, and gains
`samples: Samples`, a `pub(crate) enum Samples { One, Four }` whose `count()` fills
`wgpu::MultisampleState::count`. Eight samples go: GLES and WebGL2 do not guarantee them and no
path asks for them.

A draw's count is its target's (§3), which replay reads when it keys the draw; the record names
the family, not the count. The families split into two closed sets:

- Built at both counts, the families that draw into a content target: tessellated geometry, the
  instanced shapes, glyphs, gradients, image shaders, the texture and filtered-image composites,
  fragment programs, the early-Z families, the composites that write a content target from a
  reader's result (the advanced-blend composite, the portable isolation's composite, the path
  shadow's composite), and the isolation's geometry, which draws into a pair at its target's
  count (§4).
- Built at `Four` only, the seeding draw of §3; at `One` only, every family that draws into an
  effect, mask or presentation target: the filter passes, clip-mask membership, the mipmap and
  blit pipelines, the path shadow's silhouette and blur.

The worker's lists (`pipelines/warmup.rs`) hold each content family at both counts, so ADR-0420's
key space stays closed and known before the first frame: it is kinds times blend modes times the
counts a kind is built at. The code change rewrites ADR-0420's key-space sentence and count lines
to that product, and the warm-up tests assert the new lengths. ADR-0420 names "MSAA variants of
the shape pipeline" as a revisit trigger; this record meets it with a second count per content
family and no other variant. wgpu refuses a draw whose pipeline count differs from its
attachment's, so a draw keyed at the wrong count fails every readback test that draws it.

### §2 A content target and its two halves

A content target is an attachment that drawn content lands in: the frame's root (the candidate
of a retained plan, the surface texture of a direct one), an `OpacityLayer` or `SaveLayer`
offscreen, a `Filter`'s content offscreen, an `AdvancedShape` foreground, a damage rect of a
partial frame (§3) and the live 2D surface of a 3D scene.

Replay draws into one through a `RenderTarget` whose fields are private to its module. At `Four`
it holds the four-sample attachment, whose only usages are `RENDER_ATTACHMENT` (and
`TRANSIENT_ATTACHMENT` under §3), and the single-sample image it resolves into; at `One` it holds
the image. A pass takes its colour attachment from `RenderTarget::color_attachment(load, store)`,
which attaches the multisample view with the image as its resolve target at `Four` and the
image at `One`. A reader (a backdrop copy, an advanced blend, the portable isolation, a filter,
the presentation blit) gets the resolved image through `RenderTarget::sampled()`, a
`SampledImage` that yields a `wgpu::BindingResource` and a copy source and no view a pass can
attach. So outside the module no pass can write the single-sample half of a four-sample target,
and nothing samples or copies the multisample half. The early-Z depth attachment takes the
target's count. Effect, mask and presentation targets keep their own attachments.

A target draws at `Four` only if its working format's `TextureFormatFeatures` carry
`MULTISAMPLE_X4` and `MULTISAMPLE_RESOLVE`. `Rgba8Unorm` and `Bgra8Unorm` carry both on every
backend wgpu runs (`wgpu-hal/src/gles/adapter.rs:1195-1206` for GLES; WebGPU guarantees both). A
wider working format without them keeps ADR-0256's selection unchanged and draws its targets at
`One` (§3's downgrade), so HDR content on such an adapter keeps its range and loses path
coverage rather than the reverse.

### §3 Which targets draw at four samples, and their passes and memory

**The count.** The record marks a content target's scope when it records a draw whose edge only
samples smooth: a path fill or stroke, a dash, a hairline, a closed-form shape that is
tessellated. Instanced shapes, analytic lines, glyphs and image quads do not mark it. A marked
target draws at `Four` unless it is downgraded; an unmarked one draws at `One`, exactly as
before this record. A damage rect takes the count of the root it redraws. A target is
downgraded to `One`, with its tessellated edges aliased as before this record, when its format
lacks the flags of §2, when it is given as a view only and its first load is `Load` (it has no
image to seed from, and ADR-0103 keeps a view-only target to draws that do not read the
destination), or when the budget refuses its attachment. `GpuWork` gains `sample_downgrades`,
the targets downgraded in a frame, and the first downgrade of a window logs its reason at `warn`.

**One plan.** The frame graph owns every pass on a content target. It builds the target's pass
plan from the record's run kinds and the device's capabilities through one function,
`CoverageRoute::of(caps, mode, clip)`, the decision replay's `run_needs_portable` makes today,
which moves to the graph. Replay opens exactly the passes the plan lists and reads the route
from it; it decides no route of its own. A *break* is any pass the plan opens on a content target
after its first: a segment boundary, a filter, a layer, a backdrop, an advanced blend, a shader
fill, a 3D scene, the portable isolation's composite, a filtered cached image, the
destination's first clear.

**Load, store, resolve.**

- A `Four` target drawn in one pass with no break: `LoadOp::Clear`, `StoreOp::Discard`, resolved
  at the end of the pass. Where `AdapterInfo::transient_saves_memory` is `Some(true)` the
  attachment takes `TextureUsages::TRANSIENT_ATTACHMENT` (ADR-0429 option 5), and a tile-based
  GPU keeps its samples in tile memory.
- A `Four` target with breaks: the attachment is stored at each break and loaded when the target
  resumes, and it is never transient. It resolves at a break when a reader of the target runs
  before its next pass, and at its last pass. An edge drawn before a break keeps its samples.
- A pass that writes the target's pixels from a reader's result (the advanced-blend composite,
  the portable isolation's composite) draws a full-coverage quad into the multisample half with
  the resolve attached: inside the composite's crop every sample of a pixel takes the composited
  colour, which was computed from the resolved average. An earlier edge inside that crop keeps
  its resolved coverage and loses its samples, so a later draw that meets it blends against the
  average, as at one sample.
- A `Four` root whose first load is `LoadOp::Load` and whose image is held (a second flush into
  the same target on a shared encoder, `render_to_texture` over existing pixels) is seeded: the
  image is copied into a sampled scratch and drawn at four samples into the attachment by a
  full-target quad, one copy and one pass. A window frame never loads its root: a full frame
  clears it and a partial frame draws its rects as below.
- A partial frame: each damage rect is a content target of its own, cleared and redrawn at the
  rect's origin through the attachment origin an offscreen already uses. At `Four` its
  attachment and resolve scratch come from the pool, and after each resolve the rect is copied
  from the scratch into the candidate, before any reader of the frame runs: the candidate stays
  the frame's one single-sample image, and a backdrop read across the rect's border reads
  committed pixels outside it.

**Holding and admitting.**

- The root's four-sample attachment is held by the retained target, beside the candidate, while
  consecutive frames draw the root at `Four`; it is released on the first frame that draws the
  root at `One` and when the surface resizes.
- Offscreen attachments and resolve scratches come from the texture pool, whose key becomes the
  attachment's whole class: width, height, format, sample count and usages. A transient
  attachment and a stored one never take each other's texture, and no multisample texture is
  created with `TEXTURE_BINDING`. `TextureDesc::size_bytes` multiplies by the sample count. The
  pool keeps multisample attachments idle up to the previous frame's peak of live multisample
  bytes, beside its 64 MiB for single-sample textures, so a steady frame takes every attachment
  from the pool and a frame that needs fewer releases the rest. The resolve scratches round
  each dimension up to a multiple of 64 px, the tile's `SSAA_BUCKET_ALIGNMENT`, which moves into
  the pool.
- Every multisample attachment and the early-Z depth attachment are reserved through
  `reserve_prepared` on each frame that uses them, whether created, taken from the pool or held
  by the retained target, as `admit_foreground_target` already reserves a foreground. A refusal
  downgrades the target to `One` for that frame; early-Z keeps its ordered fallback.
- Memory: a multisample colour attachment is 4x the bytes of its colour target (a 1920x1080
  `Rgba8Unorm` target: 8,294,400 B, its attachment 33,177,600 B; at 3840x2160, 132,710,400 B; a
  3840x2160 `Rgba16Float` attachment, 265,420,800 B, takes all but 3 MB of the 256 MiB budget
  and is downgraded once anything else is prepared). A frame's peak is the sum of the
  attachments live at once: a root stored across three marked layers of other sizes holds the
  root's and each layer's attachment together, plus each resolve scratch, plus the early-Z depth
  attachment at four samples while a segment takes the early-Z path. Attachments alias in the
  frame graph only where their descriptors match and their lifetimes are disjoint (ADR-0429).
  `GpuWork` gains `texture_creations`, the textures the pool and the retained target created for
  a frame, and `multisample_bytes_peak`, the plan's peak of live multisample and depth bytes.
  The fields `flui-runtime`'s frame trace (`ui_runtime/frame.rs`) and `flui-testing`'s
  `FrameReport` mirror from `GpuWork` gain them.

### §4 Every path draws in its target's pass

The SSAA tile goes with its eligibility. A path fill or stroke, and a closed-form shape that is
tessellated, in any of the 14 Porter-Duff modes, is tessellated into the current segment and
drawn with `blend_state_for(mode)`; its target is marked (§3), so it draws at four samples unless
the target is downgraded. The blend runs per sample and the resolve averages the samples. Where
the samples under a pixel held one colour `d` (no earlier edge crossed the pixel), the result is
`c * B(s, d) + (1 - c) * d` for the covered fraction `c`, which is the coverage interpolation
ADR-0103 asks of every mode; `Plus` saturates per sample before it. Where an earlier edge drawn
in the same pass crossed the pixel, each sample blends with its own destination, so two paths
drawn in the target's pass that meet at a fractional coordinate leave no background seam. A
path that goes through a reader (below) blends its shared edge against the resolved average
(§3), as at one sample.

The segment no longer closes after a tessellated draw whose mode is not `SrcOver`: a segment
replays its runs in recorded order, and early-Z, the one reordering, admits only `SrcOver`
runs (`replay/flush/early_z.rs:495`), so the close orders nothing.

A path under an antialiased clip takes the route a direct shape under that clip takes
(ADR-0102, ADR-0103), whose clip coverage is per pixel. Where that coverage folds into alpha,
the path draws in the target's pass. Where it cannot (`Plus`, and the `Replacing` and `Masking`
modes on a device without `DUAL_SOURCE_BLENDING`, as `CoverageRoute::of` decides), the portable
isolation draws the path's geometry at the target's count into a premultiplied and coverage pair
the size of its crop, which at `Four` resolves into the single-sample pair the composite reads;
the composite is ADR-0103's and writes the target as §3 states. The path's edge keeps its
samples' coverage and the clip's edge keeps the mask's. The pair is transient where §3 allows,
and the isolation's copy and composite are breaks of the target. With `DUAL_SOURCE_BLENDING` the
coverage pipelines draw in the target's pass.

A path in one of the 15 advanced modes is an `AdvancedShapeOp` whose foreground is a content
target, marked like any other: it takes the foreground pass, backdrop copy and composite every
advanced draw takes, and its edges add nothing to them. "No pass per path" holds for the 14
Porter-Duff modes, which is what the tile's five passes were spent on.

### §5 A tessellated stroke thinner than a pixel

An undashed, shaderless `SrcOver` line keeps its analytic quad (ADR-0425's Line row), at any
width. The rule here is for a stroke that tessellates (a path stroke, a dash, a line in another
mode or with a shader), at either count:

- In an `Absorbing`, `Saturating` or `Advanced` mode, a stroke whose device width is below one
  pixel is tessellated one device pixel wide and its alpha is multiplied by its device width,
  the mean of the device lengths of its width along the two axes. Skia's
  `DrawTreatAAStrokeAsHairline` computes a modulated hairline's coverage this way
  (`src/core/SkDraw.cpp:820-840`).
- In a `Replacing` or `Masking` mode, a scaled alpha would replace the destination with a
  fainter colour instead of covering less of it, and a widened stroke would clear or replace
  1/w times its weight. The stroke is tessellated at its true width and its coverage is the
  sample mask's. A stroke under about a quarter pixel can miss every sample of a pixel row
  (dropout), so it draws as a broken line along an axis and at its weight on average across
  angles.
- A width-0 hairline stays one device pixel at full alpha (ADR-0098 §6).

Impeller floors an MSAA stroke at half a physical pixel to avoid dropout and scales its alpha
by `clamp(20 w, 0, 1)` below that (`stroke_path_geometry.cc:23-25`, `:568-596`), so the scale
saturates at 0.05 px and a 0.1 px line draws five times its weight; flutter/flutter#138682 and
#188590 record thin lines drawn jagged and too heavy.

### §6 Shapes keep their analytic coverage

Instanced shapes, analytic lines and glyphs keep computing coverage in the fragment shader.
Their quads reach 1.5 device px past the shape (`rect_instanced.wgsl:103`, `FRINGE` in
`replay/flush/early_z.rs`), where the analytic coverage is already 0. Every sample of a pixel
whose coverage is above 0 lies inside the quad, so the sample mask is full there and an edge is
not smoothed twice. Alpha-to-coverage stays off: it would quantise analytic coverage to five
levels. An image quad computes no edge coverage, so in a `Four` target its rotated or fractional
edge takes the sample mask's coverage, and in a `One` target it stays as it is.

### §7 What goes

- `replay/ssaa.rs`: `SsaaDownsamplePipeline`, `GpuReplay::render_ssaa_path`,
  `downsample_ssaa_tile`; `PipelineSet::ssaa_downsample` with its construction and
  destructuring (`pipelines/set.rs`, `pipelines/deferred.rs`). `SSAA_BUCKET_ALIGNMENT` moves into
  the pool (§3).
- `is_tile_safe_for_ssaa`, `SSAA_AREA_THRESHOLD_PX_SQ`, `is_ssaa_eligible`
  (`pipelines/variants.rs:315-412` and their uses); `PipelineKey::MSAA_4X`, `MSAA_8X`,
  `msaa_samples`; `run_needs_portable` in replay, whose decision moves to `CoverageRoute::of`.
- `SsaaPathOp` and `DrawItem::SsaaPath` (`record/command_ir.rs`) and their arms (`painter.rs`,
  `graph/frame.rs`, `replay/items.rs`, `painter/tests/frame_graph.rs`);
  `DrawBatcher::divert_path_to_ssaa` and `submit_transformed_and_divert_to_ssaa` with their
  callers in `record/batches/paths.rs` and `record/batches/shapes.rs`;
  `path_aabb_area_device_px_sq` (`record/batches/paths.rs`), whose one use is the tile's
  eligibility; the segment close after a non-`SrcOver` tessellated draw (`record/batches.rs`).
- The tile's tests in `painter/tests.rs` (`closed_form_path_fill_fits_without_ssaa_attachments`,
  `reused_ssaa_tiles_do_not_retain_previous_geometry`,
  `clipped_out_ssaa_path_needs_no_tile_or_mask_allocation`,
  `ssaa_path_renders_within_its_recording_allowance`) and
  `ssaa_saturated_plus_clamps_before_coverage` in `tests/coverage_blend_readback.rs`, whose
  saturating `Plus` case the Confirmation's blend table holds; `rounded_rect_route_quality`
  compares against the oracle instead of the tile.
- `SegmentPool::take_ssaa_buffers` and `park_ssaa_buffers` keep their other user, the path
  shadow (`record/batches/paths.rs`), under a name that says what they pool. `BOX_DOWNSAMPLE`
  stays: the filters use it (`filters/pass.rs`).
- The documents that describe the tile are rewritten in the change that deletes it:
  `crates/flui-engine/ARCHITECTURE.md` (its offscreen-effects row, the debug-group, segment,
  budget, coverage, test and frame-graph paragraphs that name SSAA tiles), the comments and
  labels that name the tile (`record/batches/gradients.rs`, `shaders/texture_instanced.wgsl`,
  `benches/render_throughput.rs`, `FLUI SSAA Path`, `SSAA Tile Composite`), and the
  `docs/gaps.md` entry of ADR-0429, which counts the SSAA tile among the pool paths.

### Consequences

- Good, because every tessellated fill, stroke, dash, hairline and shape edge has coverage in
  all 29 modes, under a clip too, the seven the tile refused included.
- Good, because a frame, layer or filter offscreen without a tessellated edge allocates,
  binds and draws what it does now.
- Good, because a Porter-Duff path costs no pass and no texture: deleting `DrawItem::SsaaPath`
  and the non-`SrcOver` segment close removes the breaks each path forced, so a frame of N such
  paths among other content draws them in its content pass instead of 5N tile passes and up to
  N + 1 segment passes.
- Good, because the CPU does no rasterisation: a moving path costs the tessellation it costs now.
- Good, because a target the budget or the format cannot serve at four samples still presents,
  at one sample, and says so in `GpuWork::sample_downgrades`.
- Bad, because a target that holds one path writes four samples for all its content and
  resolves: on Direct3D 12, a desktop Vulkan driver and lavapipe that is memory and bandwidth
  (4x the colour target), and on lavapipe the samples are CPU work. The Confirmation's bar
  measures it at 1920x1080 and 3840x2160.
- Bad, because the worker builds every content family at two counts, about doubling the
  pipelines it builds before the first frame and their share of the start-up time ADR-0420
  bounds; the warm-up tests hold the new list lengths.
- Bad, because a geometric edge has five levels of coverage, as the 2x tile had; near-horizontal
  edges step where the analytic shapes do not. Graphite falls back to a CPU atlas where it
  avoids MSAA; FLUI's fallback is one sample.
- Bad, because a 3840x2160 `Rgba16Float` window with paths, or a frame whose marked layers do not
  fit the budget beside it, draws those paths aliased until the budget is raised.
- Bad, because a target with breaks stores and reloads its samples at each one, which a
  tile-based GPU pays in bandwidth, and its attachment cannot be transient; a `Load` root pays a
  copy and a seeding pass. A draw composited from a reader flattens the samples of its crop.
- Bad, because a frame that alternates between drawing paths and not creates the root's
  attachment on each switch; `texture_creations` counts it.
- Bad, because a `Replacing` or `Masking` stroke under a quarter pixel drops out along an axis.
- Bad, because where a translucent stroke's triangles overlap (the inner side of a sharp join, a
  stroke that crosses itself) the overlap is blended twice, at four samples as at one.
- Neutral, because every golden frame with a tessellated edge changes, and a rotated image in a
  target with a path gains edge coverage: each re-blessed golden is the aliased edge it
  replaces, and the code change says so for each.
- Neutral, because WebGL2 resolves nothing from a four-sample `Bgra8Unorm` attachment in a pass
  without draws (gfx-rs/wgpu#11415); a WebGL2 run is a row of
  `crates/flui-native/platform-parity.toml`.

### Confirmation

- The compiler: `DrawItem` has no `SsaaPath` and `FrameGraphBuilder::items` matches every
  variant with no wildcard arm; `PipelineKey` has no sample bit; `RenderTarget`'s fields are
  private to its module, so a content pass outside it attaches only what
  `RenderTarget::color_attachment` returns and a reader holds only a `SampledImage`.
- wgpu's validation: a pipeline keyed at another count than its attachment's fails every
  readback test that draws it.
- `a_path_free_frame_holds_no_multisample_attachment`: a frame of rects, text, images, layers
  and a filter, full and partial, reports `GpuWork::multisample_bytes_peak` 0 and
  `sample_downgrades` 0, and its render passes, draws and texture creations equal those of the
  same frame drawn with every target forced to `One`.
- Before the tile is deleted, the code change measures a `path_scene` group of
  `crates/flui-engine/benches/render_throughput.rs` (full and partial frames at 1920x1080 and
  3840x2160, drawn through `render_to_texture` or a retained target, which keep four samples)
  on the tile and on this record, on lavapipe and on a Direct3D 12 GPU without tile memory, and
  writes the pairs into its pull request. It merges if the path scene is no slower on either. A
  failure leaves the tile in place and opens a record that weighs option 3 for the adapters
  that fail.
- `path_edges_match_the_coverage_oracle`, a table in a new
  `crates/flui-engine/src/tests/path_coverage_readback.rs`: a 6x6 px fill, a 300 px fill rotated
  17°, a self-intersecting star under even-odd and nonzero, strokes 0.25, 0.5, 1 and 3 px wide at
  0°, 17° and 45° in `SrcOver` with a shader (so they tessellate), in `Src`, `Plus`, `DstIn` and
  `Multiply`, the 0.5 px strokes again under a (1, 3) scale, a dash and a hairline. Every edge
  run of a 17° edge holds the three fractional levels 1/4, 1/2 and 3/4, which two samples cannot
  produce; the mean error against the 8x8 oracle of `tests/aa_oracle.rs` is at most 1/8; a thin
  `SrcOver`, `Plus` or `Multiply` stroke's summed alpha across its width is within 1/8 of its
  device width, the mean of its two axis lengths under the (1, 3) scale; a 0.25 px `Src` or
  `DstIn` stroke at 17° covers its width within 1/4 summed along 32 px. A rotated image quad in a
  target holding a path matches the oracle at its edge.
- `every_blend_mode_covers_a_path_edge`, a table of the 29 modes in the same module, each mode
  without a clip and under a rounded clip, on the device's dual-source route and with
  dual-source forced off in `CoverageRoute::of`'s capabilities: a path over a two-colour
  backdrop, its edge pixels matched to `Color::blend` interpolated by the oracle's coverage,
  within the same tolerance. The `Plus` rows use a source and backdrop whose red channels sum
  above 1, in the target's pass and through the isolation, so clamping before and after
  coverage give different pixels.
- `paths_that_meet_leave_no_seam`: two paths drawn in the target's pass, in `SrcOver` and in
  `Src` with dual-source, sharing a fractional edge read back the fill colour along it.
- `a_frames_porter_duff_paths_draw_in_its_content_pass`: for each of the 14 Porter-Duff modes,
  `GpuWork::render_passes` of a frame of one large path and of 100 large fills and strokes among
  rects are equal, and `GpuWork::texture_creations` of the second warm frame is 0.
- `replay_opens_the_passes_its_plan_lists`: for a segment broken by a portable isolation (with
  dual-source on and forced off), a filtered cached image and an advanced blend, the passes
  replay opens equal the plan's, and a table over the plan with `transient_saves_memory` given
  as `Some(true)` and `None` gives each target its load, store, transience and resolve points:
  one pass (clear, discard, transient), breaks (stored, not transient, resolved before each
  reader), a partial rect.
- `an_advanced_draw_survives_the_next_resolve`: a Multiply path between two segments of rects,
  its pixels present after the frame's last resolve.
- `a_loaded_root_keeps_its_pixels`: a `render_to_texture` over a texture holding a pattern, with
  a path drawn over part of it, keeps the pattern outside the path byte for byte; the same frame
  through `render_to_view` draws at one sample and reports one downgrade.
- `a_partial_frame_keeps_the_pixels_outside_its_rects`: a path crossing a damage rect's border;
  pixels outside the rect equal the committed frame byte for byte, pixels inside equal a full
  frame's.
- `a_frames_multisample_bytes_are_the_sum_of_its_live_attachments`: a 3840x2160 root stored
  across three marked layers of other sizes reports `multisample_bytes_peak` equal to the sum
  of their attachments, the resolve scratches and the early-Z depth; on the second warm frame
  `texture_creations` is 0 and the budget is charged the same peak, so a budget set between the
  first frame's other preparations and that peak downgrades on the warm frame too.
- `a_refused_attachment_draws_at_one_sample`: a 3840x2160 `Rgba16Float` root with a path and a
  layer under the default budget presents, reports a downgrade, and its next frame does the
  same without a retry loop.
- `a_format_without_four_samples_draws_at_one_sample`: a working format whose features lack
  `MULTISAMPLE_RESOLVE` draws a path frame at one sample and reports one downgrade.
- ADR-0420's `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` and
  `a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for`, with path-free and path
  frames in every mode added: `RasterCounters::pipeline_builds` stays 0.
  `crates/flui-engine/tests/warm_frame_allocations.rs` holds a warm path frame, full and partial,
  at 0 allocations.
- A perf scenario of a path-heavy frame (200 icon fills under 256 px², 50 large concave fills,
  200 strokes from 0.5 to 3 px, dashes) in `tests/perf/`, whose baseline holds its render
  passes, draws, texture copies, texture creations and multisample bytes.
- Rows of `crates/flui-native/platform-parity.toml`: the readback tables on Metal, a Vulkan
  device, GLES 3.0 and WebGL2, and the transient, discard and resolve rules of §3 on a tile-based
  GPU (Metal on iOS, a mobile Vulkan driver), where a wrong plan is a validation error CI's
  lavapipe (`transient_saves_memory: None`) cannot raise.
- Revisit when a path scene misses its frame budget at four samples on an adapter: option 3 as
  that adapter's route.

## Pros and cons of the options

### 1. Four samples on every content target

- Good, because per-sample fixed-function blending gives coverage to every Porter-Duff mode,
  `Replacing` and `Masking` included, with the blend states the engine has.
- Good, because one count per family keeps the key space as it is, and Flutter draws this way:
  "On desktop and mobile 4x MSAA is used for all rendering calls" (*Anti-aliasing*).
- Bad, because every target pays 4x its colour bytes and a resolve in frames that draw no path,
  on the non-tiling GPUs where Graphite avoids MSAA for its memory; a 4K HDR window's root alone
  nearly fills the 256 MiB budget, and with no lower count to fall to, a refusal fails the frame.
- Bad, because a view-only target that loads cannot be seeded, so `render_to_view` fails.

### 2. Four samples only around tessellated draws

- Good, because only the passes that draw a path pay for samples.
- Bad, per segment: a segment with tessellated draws must start its attachment from the
  target's pixels, and no copy writes into a multisample texture, so each such segment costs a
  copy of its region, a seeding draw, a resolve into a scratch and a copy back.
- Bad, per frame: one path anywhere puts every target of the frame at four samples, its path-free
  offscreens included, which option 8 does not.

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

- Good, because it is built and pinned by tests.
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
  that precision, not only paths; under option 8 a clip in a `One` target would need the mask
  anyway.
- Bad, because every clipped target gains a four-sample stencil attachment (another 4x its
  colour bytes at `Depth24PlusStencil8`), a clip change costs a stencil-write pass or draw, and
  nested clips need stencil reference counting the engine does not have.
- Neutral, because the isolation it would remove runs only for `Plus` and, without dual-source
  blending, the seven `Replacing` and `Masking` modes under an antialiased clip.

### 8. Four samples on each target whose record holds a tessellated edge

- Good, because it has option 1's coverage in all 29 modes where a path is drawn, and the
  targets without one keep today's passes, bytes and pipelines.
- Good, because a target that cannot take four samples (budget, format, a view-only load) has a
  route: one sample, as before this record.
- Good, because Graphite takes this rule: a pass is multisampled when a draw in it requires it
  (`Renderer.h:312` `kRequiresMSAA`, `DrawList.cpp:88`, `RenderPassDesc.cpp:73`), with MSAA one of
  several path strategies (`Device.cpp:473-489`).
- Bad, because content families are built at two counts (§1), and a target that switches count
  between frames creates its attachment again.
- Bad, because a target with one path pays four samples for all its content.

## More information

- What is not measured: the frame time of a path scene on lavapipe and on a hardware driver,
  before and after; the start-up time of the doubled warm-up lists; the cost of a break's store
  and reload on a tile-based GPU; the saving of `TRANSIENT_ATTACHMENT` on Metal and a mobile
  Vulkan driver; WebGL2 and GLES 3.0 runs. The Confirmation's measurement, tests and parity rows
  produce them.
- wgpu 31.0.1: GLES reports 2x and 4x for every renderable colour format below eight samples
  (`wgpu-hal/src/gles/adapter.rs:1195-1206`) and resolves through its `ResolveAttachment`
  command (`wgpu-hal/src/gles/queue.rs`); `TRANSIENT_ATTACHMENT` admits only
  `RENDER_ATTACHMENT` beside it and requires a cleared load and a discarded store
  (`wgpu-types/src/texture.rs:197-206`); `AdapterInfo::transient_saves_memory` says whether it
  saves memory (`wgpu-types/src/adapter.rs:216`).
- Open wgpu defects on the GL path: gfx-rs/wgpu#5263 (a four-sample texture with
  `TEXTURE_BINDING` on WebGL2), #2117 (GL multisample textures that are not render targets),
  #11415 (WebGL2 resolve of `Bgra8Unorm` in a pass without draws).
- Impeller allocates a four-sample colour and depth-stencil target only to keep its resolve when
  it flips a pass (flutter/flutter#198455); here a target without a tessellated edge allocates
  no multisample attachment, and the early-Z depth attachment exists only while a segment takes
  the early-Z path.
- Skia: `DrawTreatAAStrokeAsHairline` treats a stroke whose mapped width is at most one pixel as
  a hairline whose coverage is the mean of the two mapped lengths
  (`src/core/SkDraw.cpp:820-840`). Graphite uses MSAA where
  it can, and on older integrated GPUs and on non-tiling GPUs, for speed and memory, rasterises
  those paths on the CPU into an atlas (*Introducing Skia Graphite*,
  2025-07-08).
