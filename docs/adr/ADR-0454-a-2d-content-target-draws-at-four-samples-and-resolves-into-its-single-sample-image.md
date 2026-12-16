# ADR-0454: A 2D content target draws at four samples and resolves into its single-sample image

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md), its sentences
  on the SSAA tile only (SSAA `Plus` resolving an independent geometry plane, the tile skipped
  before admission, SSAA destinations carrying their backing textures); the portable isolation of
  a direct primitive stays
- **Related:** [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md)
  (a sample count changes a key the worker builds and adds none),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (its option 5, memoryless attachments, is built here for the multisample attachments),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) (a clip mask's coverage),
  [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 (a hairline is one device pixel),
  [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (the early-Z depth attachment takes the target's sample count),
  [ADR-0404](ADR-0404-the-webs-webgl2-fallback-is-a-feature-an-application-names.md) (WebGL2 is a
  target)
- **Sources:** `gfx-rs/wgpu@v31.0.1` `wgpu-hal/src/gles/adapter.rs:437`, `:1195-1206`,
  `wgpu-types/src/texture.rs:197-206`, `wgpu-types/src/adapter.rs:214`;
  `google/skia@673110b26e6def7cd6194884158a2fa6868245c0 src/core/SkDraw.cpp:820-840`;
  `flutter/engine@871d4811d1eff8a4c6c1bc69d858684a7623cd2e impeller/entity/geometry/stroke_path_geometry.cc`
  (`kMinStrokeSizeMSAA`); [Flutter, *Anti-aliasing*](https://docs.flutter.dev/perf/antialiasing);
  [*Introducing Skia Graphite*](https://blog.google/chromium/introducing-skia-graphite-chromes/)
  (2025-07-08); linebender/vello#1380

## Context and problem statement

`flui-engine` antialiases an instanced shape analytically and a large path through a
supersampled tile, and leaves every other path edge aliased. At `a7bc3b3989`, paths from
`crates/flui-engine/src/`:

| Fact | Where |
|---|---|
| Rect, rounded rect, oval and superellipse instances compute coverage in the fragment shader over a quad dilated 1.5 device px past the shape | `shaders/rect_instanced.wgsl:86-113` |
| A path fill whose bounds cover at least 256 device px² in an `Absorbing`, `Saturating` or `Advanced` mode becomes a `DrawItem::SsaaPath`: a 2x tile, a box downsample and a composite, five render passes and two textures a path | `record/batches/paths.rs:888-917`, `pipelines/variants.rs:379-412`, `replay/ssaa.rs` |
| The seven `Replacing` and `Masking` modes (Clear, Src, SrcIn, SrcOut, Modulate, DstIn, DstAtop), every fill under 256 px², every stroke, dash and hairline, and the non-`SrcOver` closed-form shapes `shapes.rs` tessellates draw at one sample | `record/batches/paths.rs:902-905`, `record/batches/shapes.rs:246-290`, `record/command_ir.rs:975-980` |
| `PipelineKey::MSAA_4X` and `MSAA_8X` are read by `msaa_samples()` and set by no 2D path; the 3D scene alone draws at four samples | `pipelines/variants.rs:43-44`, `:89`; `graph.rs:336` |
| Each `DrawItem::Segment` begins a render pass on its target, so an item between two segments, an SSAA path among them, ends one pass and begins the next | `replay/flush.rs:432` |
| A partial frame copies the committed image into a candidate and redraws each damage rect in a pass of its own, clearing inside the rect; the candidate is blitted to the swapchain | `frame/retained_target.rs:212-230`, `frame/damage.rs:175-192`, `frame/protocol.rs:424-520` |
| The early-Z path draws with a `Depth32Float` attachment of the target's size | `replay/flush/early_z.rs:144` |

The engine runs on Vulkan, Metal, Direct3D 12, GLES 3.0 and WebGL2 with no compute shader,
storage buffer or indirect draw. Which route gives every path fill and stroke edge, in each of
the 29 blend modes, its coverage without a pass per path, on all five?

## Decision drivers

- Every edge: fills of any size, strokes, dashes and hairlines, in the 14 Porter-Duff and the 15
  advanced modes. A mode that changes pixels a transparent source covers (`Replacing`,
  `Masking`) gets coverage too, not an aliased exception.
- No render pass and no texture per path. The targets of
  `docs/plans/specs/engine-capabilities/requirements.md` (EC1): 0 extra passes a path (now 5), 0
  aliased edges in goldens of strokes, dashes, small fills and the 29 modes, a path scene's frame
  time on lavapipe no worse than now, the target's antialiasing memory at most 4x its colour
  target.
- Vertex and fragment stages only. GLES 3.0 and WebGL2 have no sample shading (wgpu sets
  `DownlevelFlags::MULTISAMPLED_SHADING` only for GLES 3.2 or `OES_sample_variables`,
  `wgpu-hal/src/gles/adapter.rs:437`) and WebGL2 cannot sample a multisample texture
  (gfx-rs/wgpu#2117, #5263).
- A partial frame touches the pixels of its rects, not the target.
- No pipeline is built on a frame (ADR-0420): a sample count is a property of keys the worker
  already builds, not an axis that multiplies its list.
- CPU time per frame does not grow with the number of paths that move: an animated path is not
  rasterised again on the CPU each frame.
- One route per primitive: the replaced tile leaves with every user and document.

## Considered options

1. Four-sample MSAA on every 2D content target, resolved into its single-sample image in its own
   pass (Impeller; Skia Graphite's route for general paths).
2. Four samples only where tessellated geometry is drawn: per segment pass, or per frame.
3. A CPU coverage-mask atlas: paths rasterised to A8 on the CPU and drawn as textured quads
   (Graphite's fallback).
4. Sparse strips: strip coverage on the CPU, filled by vertex and fragment shaders (Vello
   hybrid).
5. An edge fringe at tessellation: a one-pixel ring whose coverage falls from 1 to 0.
6. Keep the 2x supersampled tile and widen what it takes.

## Decision

Chosen option: 1, because it alone gives coverage in all 29 modes through the fixed-function
blend the engine already has, with no CPU work and no pass per path, at the one sample count
every wgpu backend guarantees ("The lowest supported level in GLE3.0/WebGL2 is 4X",
`wgpu-hal/src/gles/adapter.rs:1202`). Its price is memory and bandwidth per frame, which §3
bounds and the Confirmation measures.

### §1 A pipeline's sample count is part of its key

`PipelineKey` loses the `MSAA_4X` and `MSAA_8X` bits and `msaa_samples()`, and gains
`samples: Samples`, a `pub(crate) enum Samples { One, Four }` whose `count()` fills
`wgpu::MultisampleState::count`. Eight samples go: GLES and WebGL2 do not guarantee them and no
path asks for them.

A family that draws into a content target (§2) is built at `Samples::Four`: tessellated
geometry, the instanced shapes, glyphs, gradients, image shaders, the texture and filtered-image
composites, fragment programs, the composites of coverage isolation, the path shadow's composite
and the early-Z families. A family that draws only into an effect, mask or presentation target
stays at `Samples::One`: the filter passes, clip-mask membership, the mipmap and blit pipelines,
the path shadow's silhouette and blur. The worker's lists (`pipelines/warmup.rs`) change the
count of their keys, not their length; a family drawn into both kinds of target is listed once
for each count. wgpu refuses a draw whose pipeline count differs from its attachment's, so a
family in the wrong list fails every readback test that draws it.

### §2 What a content target is

A content target is an attachment that drawn content lands in: the frame's root (the candidate
of a retained plan, the surface texture of a direct one), an `OpacityLayer` or `SaveLayer`
offscreen, a `Filter`'s content offscreen, an `AdvancedShape` foreground and the live 2D surface
of a 3D scene. The frame graph declares each as a pair with `RenderGraph::write_msaa_color`
(`graph.rs:160`): a four-sample attachment whose only usage is `RENDER_ATTACHMENT`, and the
single-sample image it resolves into. Nothing samples, copies or reads the multisample
attachment. Every reader (a backdrop copy, an advanced blend, coverage isolation, a filter, the
presentation blit) reads the resolved image. The early-Z depth attachment takes the content
target's sample count.

A slot whose content format lacks `MULTISAMPLE_X4` or `MULTISAMPLE_RESOLVE` in its
`TextureFormatFeatures` is refused at configuration with
`Error::ContentFormatNotMultisampled { format }`, before its first frame: there is no
one-sample content route to fall back to.

### §3 The frame graph owns the multisample attachment's load, store, resolve and memory

- A content target drawn in one pass: `LoadOp::Clear`, `StoreOp::Discard`, resolved at the end
  of the pass. Where `AdapterInfo::transient_saves_memory` is `Some(true)` the attachment takes
  `TextureUsages::TRANSIENT_ATTACHMENT` (ADR-0429 option 5), and a tile-based GPU keeps its
  samples in tile memory.
- A content target whose passes another item breaks (a filter, a layer, a backdrop, an advanced
  blend, a shader fill, a 3D scene): the attachment is stored at each break and loaded when the
  target resumes, and it is not transient. It resolves at a break only when a reader of the
  target runs before its next pass, and at its last pass. An edge drawn before a break keeps its
  samples.
- A partial frame: each damage rect is a content target of its own, drawn at the rect's origin
  through the attachment origin an offscreen already uses, with its multisample attachment and
  resolve scratch taken from the pool in the rect's size bucket. After each resolve the rect is
  copied from the scratch into the candidate, before any reader of the frame runs: the candidate
  stays the frame's one single-sample image, and a backdrop read across the rect's border reads
  committed pixels outside it. A full plan resolves into the candidate directly.
- Memory: a multisample colour attachment is 4x the bytes of its colour target (a 1920x1080
  `Rgba8Unorm` target: 8,294,400 B, its attachment 33,177,600 B; at 3840x2160, 132,710,400 B).
  Attachments whose lifetimes are disjoint alias in the frame graph. A partial rect adds its
  resolve scratch, at most the rect's bucket. The early-Z depth attachment, `Depth32Float` at
  four samples, adds another 4x the colour bytes while a segment takes the early-Z path; it is
  outside the colour target the requirement bounds, transient on a tile-based GPU, and the
  Confirmation's byte test reports it beside the colour bytes.

### §4 Every path draws in its target's pass

The SSAA tile goes with its eligibility. A path fill or stroke, and a closed-form shape that is
tessellated, in any of the 14 Porter-Duff modes, is tessellated into the current segment and
drawn at four samples with `blend_state_for(mode)`. The blend runs per sample and the resolve
averages the samples. Where the samples under a pixel held one colour `d` (no earlier edge
crossed the pixel), the result is `c * B(s, d) + (1 - c) * d` for the covered fraction `c`,
which is the coverage interpolation ADR-0103 asks of every mode; `Plus` saturates per sample
before it. A `Replacing` or `Masking` path needs neither a second blend source nor an isolation
scratch for its geometric edge. Where an earlier edge did cross the pixel, each sample blends
with its own destination, so two paths that meet at a fractional coordinate leave no background
seam. A path under an antialiased clip mask takes the route a shape under that clip takes
(ADR-0102, ADR-0103): the mask's coverage is per pixel and independent of the sample mask.

A path in one of the 15 advanced modes is an `AdvancedShapeOp` whose foreground is a content
target (§2): it takes the backdrop copy and composite every advanced draw takes, and its edges
add no pass.

### §5 A stroke thinner than a pixel keeps its weight

A stroke whose device width is below one pixel is tessellated one device pixel wide. In an
`Absorbing`, `Saturating` or `Advanced` mode the alpha it writes is multiplied by its device
width, the mean of the device lengths of its width along the two axes, as Skia's
`DrawTreatAAStrokeAsHairline` computes the coverage of a modulated hairline
(`src/core/SkDraw.cpp:820-840`). In a `Replacing` or `Masking` mode a scaled alpha would replace
the destination with a fainter colour instead of covering less of it, so the stroke is widened
and not scaled. A width-0 hairline stays one device pixel at full alpha (ADR-0098 §6). Impeller
floors an MSAA stroke at half a physical pixel and keeps its alpha (`kMinStrokeSizeMSAA`), so a
0.1 px line draws five times its weight.

### §6 Shapes keep their analytic coverage

Instanced shapes, glyphs and image quads keep computing coverage in the fragment shader. Their
quads reach 1.5 device px past the shape (`rect_instanced.wgsl:103`, `FRINGE` in
`replay/flush/early_z.rs`), where the analytic coverage is already 0. Every sample of a pixel
whose coverage is above 0 lies inside the quad, so the sample mask is full there and an edge is
not smoothed twice. Alpha-to-coverage stays off: it would quantise analytic coverage to five
levels.

### §7 What goes

- `replay/ssaa.rs`: `SsaaDownsamplePipeline`, `GpuReplay::render_ssaa_path`,
  `downsample_ssaa_tile` and the tile's size buckets; `PipelineSet::ssaa_downsample` with its
  construction and destructuring (`pipelines/set.rs`, `pipelines/deferred.rs`).
- `is_tile_safe_for_ssaa`, `SSAA_AREA_THRESHOLD_PX_SQ`, `is_ssaa_eligible`
  (`pipelines/variants.rs:315-412` and their uses); `PipelineKey::MSAA_4X`, `MSAA_8X`,
  `msaa_samples`.
- `SsaaPathOp` and `DrawItem::SsaaPath` (`record/command_ir.rs`) and their arms (`painter.rs`,
  `graph/frame.rs`, `replay/items.rs`, `painter/tests/frame_graph.rs`);
  `DrawBatcher::divert_path_to_ssaa` and `submit_transformed_and_divert_to_ssaa` with their
  callers in `record/batches/paths.rs` and `record/batches/shapes.rs`;
  `path_aabb_area_device_px_sq` (`record/batches/paths.rs`), whose one use is the tile's
  eligibility.
- The tile's tests in `painter/tests.rs` (`closed_form_path_fill_fits_without_ssaa_attachments`,
  `reused_ssaa_tiles_do_not_retain_previous_geometry`,
  `clipped_out_ssaa_path_needs_no_tile_or_mask_allocation`,
  `ssaa_path_renders_within_its_recording_allowance`) and
  `ssaa_saturated_plus_clamps_before_coverage` in `tests/coverage_blend_readback.rs`, whose
  `Plus` row the table of the Confirmation holds at four samples;
  `rounded_rect_route_quality` compares against the oracle instead of the tile.
- `SegmentPool::take_ssaa_buffers` and `park_ssaa_buffers` keep their other user, the path
  shadow (`record/batches/paths.rs`), under a name that says what they pool. `BOX_DOWNSAMPLE`
  stays: the filters use it (`filters/pass.rs`).
- The documents that teach the tile are rewritten in the change that deletes it:
  `crates/flui-engine/ARCHITECTURE.md` (its offscreen-effects row, the segment, budget, coverage
  and test paragraphs that name SSAA tiles), ADR-0103's SSAA sentences, the comments that name
  the tile (`record/batches/gradients.rs`, `shaders/texture_instanced.wgsl`,
  `benches/render_throughput.rs`), and the `docs/gaps.md` entry of ADR-0429, which counts the
  SSAA tile among the pool paths.

### Consequences

- Good, because every path, stroke, dash, hairline and tessellated shape edge has coverage in
  all 29 modes, the seven the tile refused included, with no second blend source for them.
- Good, because a path costs no pass and no texture, and deleting `DrawItem::SsaaPath` removes
  the segment break each large path forced: a frame of N large paths among other content draws
  them in its content pass instead of 5N tile passes and N + 1 segment passes.
- Good, because the CPU does no rasterisation: a moving path costs the tessellation it costs now.
- Good, because paths that meet at a fractional coordinate leave no seam inside one target.
- Bad, because every content pass writes four samples and resolves, in frames that draw no path
  too. On Direct3D 12, a desktop Vulkan driver and lavapipe the attachment is memory and
  bandwidth (4x the colour target), and on lavapipe the samples are CPU work. The cost on a
  frame without paths is not measured.
- Bad, because a geometric edge has five levels of coverage, as the 2x tile had; near-horizontal
  edges step where the analytic shapes do not. Graphite's authors name four samples as the usual
  ceiling of MSAA and find it too slow on older integrated GPUs, where Graphite falls back to a
  CPU atlas; FLUI has no such fallback.
- Bad, because a target broken by other items stores and reloads its samples at each break,
  which a tile-based GPU pays in bandwidth, and the early-Z depth attachment grows with the
  sample count.
- Bad, because where a translucent stroke's triangles overlap (the inner side of a sharp join, a
  stroke that crosses itself) the overlap is blended twice, at four samples as at one.
- Neutral, because every golden frame with a path edge changes: each re-blessed golden is the
  aliased edge it replaces, and the code change says so for each.
- Neutral, because WebGL2 resolves nothing from a four-sample `Bgra8Unorm` attachment in a pass
  without draws (gfx-rs/wgpu#11415): the web content format is `Rgba8Unorm`, and a WebGL2 run
  is a row of `crates/flui-native/platform-parity.toml`.

### Confirmation

- The compiler: `DrawItem` has no `SsaaPath` and `FrameGraphBuilder::items` matches every
  variant with no wildcard arm; `PipelineKey` has no sample bit; a pipeline built at the wrong
  count is a wgpu validation error in every readback test that draws it.
- `path_edges_match_the_coverage_oracle`, a table in a new
  `crates/flui-engine/src/tests/path_coverage_readback.rs`: a 6x6 px fill, a 300 px fill rotated
  17°, a self-intersecting star under even-odd and nonzero, strokes 0.25, 0.5, 1 and 3 px wide at
  0°, 17° and 45°, a dash and a hairline. Every edge run holds fractional pixels, the mean error
  against the 8x8 oracle of `tests/aa_oracle.rs` is at most 1/8 (half the quantum of four
  samples), and a thin stroke's summed alpha across its width is within 1/8 of its device width.
- `every_blend_mode_covers_a_path_edge`, a table of the 29 modes in the same module: a path over
  a two-colour backdrop, its edge pixels matched to `Color::blend` interpolated by the oracle's
  coverage, within the same tolerance.
- `paths_that_meet_leave_no_seam`: two paths sharing a fractional edge read back the fill colour
  along it.
- `a_frames_paths_draw_in_its_content_pass`: `GpuWork::render_passes` of a frame of one large
  path and of 100 large fills and strokes among rects are equal, and the texture pool's
  acquisitions do not grow with the count.
- `a_partial_frame_keeps_the_pixels_outside_its_rects`: a path crossing a damage rect's border;
  pixels outside the rect equal the committed frame byte for byte, pixels inside equal a full
  frame's.
- `a_content_targets_multisample_bytes_are_four_colour_targets`: the frame graph's peak
  multisample colour bytes for a frame of one root and one layer, and the early-Z depth bytes
  beside them.
- ADR-0420's `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline` and
  `a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for`, with path frames in
  every mode added: `RasterCounters::pipeline_builds` stays 0.
  `crates/flui-engine/tests/warm_frame_allocations.rs` holds a warm path frame, full and partial,
  at 0 allocations.
- A perf scenario of a path-heavy frame (200 icon fills under 256 px², 50 large concave fills,
  200 strokes from 0.5 to 3 px, dashes) in `tests/perf/`, whose baseline file holds its render
  passes, draws and texture copies.
- Frame time: a `path_scene` group in `crates/flui-engine/benches/render_throughput.rs`, full and
  partial frames at 1920x1080, and the path-free `painter_render_50rects_gradient_text`, each
  run before the change (the tile) and after it on lavapipe and on the Direct3D 12 GPU of the
  owner's workstation; the four pairs are written into the spec's `design.md`. The path scene
  is no slower on lavapipe.
- Rows of `crates/flui-native/platform-parity.toml` for the readback tables on Metal, a Vulkan
  device, GLES 3.0 and WebGL2.
- Revisit when a frame without paths is slower after the change than before, on lavapipe or a
  hardware driver, by more than its bench's noise: option 2 per frame is the next candidate.
  Revisit option 3 as one adapter's route when a GPU misses its frame budget at four samples.

## Pros and cons of the options

### 1. Four samples on every content target

- Good, because per-sample fixed-function blending gives coverage to every Porter-Duff mode,
  `Replacing` and `Masking` included, with the blend states the engine has; the advanced modes
  keep their one route.
- Good, because the geometry is the tessellator's as now: fill rules, self-intersections and
  thin strokes need no new code beyond §5.
- Good, because Flutter draws with it: "On desktop and mobile 4x MSAA is used for all rendering
  calls" (*Anti-aliasing*), and Graphite relies on it for general paths.
- Bad, because the colour attachment is 4x the target's bytes on GPUs without tile memory, and
  frames without paths pay it.
- Bad, because breaks store and reload samples, and a partial rect needs a resolve scratch and a
  copy.

### 2. Four samples only where tessellated geometry is drawn

- Good, because a frame without tessellated draws pays nothing, and analytic content looks the
  same at either count.
- Bad, per segment: a segment with tessellated draws must start its attachment from the
  target's pixels, and no copy writes into a multisample texture, so each such segment costs a
  copy of its region, a full-sample expansion draw, a resolve into a scratch and a copy back.
- Bad, per frame: every content family is built at both counts, about doubling the key space
  ADR-0420's worker builds and the start-up time EC2 bounds, and a format whose four-sample set
  is not built yet when a frame first draws a path builds on that frame.
- Neutral, because per frame it is the fallback if option 1's path-free frames regress.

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

## More information

- What is not measured: the frame time of a path scene and of a path-free frame on lavapipe and
  on a hardware driver, before and after; the cost of a break's store and reload on a tile-based
  GPU; the saving of `TRANSIENT_ATTACHMENT` on Metal and a mobile Vulkan driver; WebGL2 and GLES
  3.0 runs. The Confirmation's bench and parity rows produce them.
- wgpu 31.0.1: GLES reports 2x and 4x for every renderable colour format below eight samples
  (`wgpu-hal/src/gles/adapter.rs:1195-1206`) and resolves through its `ResolveAttachment`
  command (`wgpu-hal/src/gles/queue.rs`); `TRANSIENT_ATTACHMENT` admits only
  `RENDER_ATTACHMENT` beside it and requires a cleared load and a discarded store
  (`wgpu-types/src/texture.rs:197-206`); `AdapterInfo::transient_saves_memory` says whether it
  saves memory (`wgpu-types/src/adapter.rs:214`).
- Open wgpu defects on the GL path: gfx-rs/wgpu#5263 (a four-sample texture with
  `TEXTURE_BINDING` on WebGL2), #2117 (GL multisample textures that are not render targets),
  #11415 (WebGL2 resolve of `Bgra8Unorm` in a pass without draws).
- Skia: `DrawTreatAAStrokeAsHairline` treats a stroke whose mapped width is at most one pixel as
  a hairline whose coverage is the mean of the two mapped lengths
  (`google/skia@673110b26e6def7cd6194884158a2fa6868245c0 src/core/SkDraw.cpp:820-840`). Graphite
  uses MSAA where the GPU allows and rasterises paths on the CPU into an atlas on older
  integrated GPUs (*Introducing Skia Graphite*, 2025-07-08).
