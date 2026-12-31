# ADR-0429: A frame's image filters and path shadows lower onto one render graph before replay

- **Status:** Accepted (2026-12-10)
- **Revised:** 2026-12-20: §1 and §3 state `replay::ReplayResources` on `FramePainter` beside
  `GpuResources` as the owner of `FrameGraph` (ADR-0458 §3 M12)
- **Revised:** 2026-12-25: a four-sample attachment and a depth are no target of the graph: the 3D scenes that had
  them left it for a plan of their own ([ADR-0542](ADR-0542-a-3d-scenes-passes-are-planned-from-what-it-holds-and-what-one-pass-alone-touches-has-no-memory.md))
- **Revised:** 2026-12-29: §1, the composite of a backdrop is drawn in the pass of the segment after it
- **Revised:** 2026-12-29: §4, the draws around a layer, a filter or a path shadow are one pass with its composite,
  layers that share no pixel share a target, the path shadows and the lone blurs of a segment share their passes, and the
  layers under modes that read what is under them share a copy of it
- **Revised:** 2026-12-30: §4, the noise of a gradient does not depend on the target, and layers under a camera and pictures
  under a map share the passes of the blurs, and so do the layers, filters and shadows inside layers that share a target,
  the picture of a 3D scene is drawn in the pass of the page, and so is what a mask cuts, and a draw under a mode that
  reads what is under it is a layer of that draw, and so is a program that masks a layer under such a mode
- **Revised:** 2026-12-31: §4, the filters of a segment share their passes whatever their steps, but for a program, a map
  after another step, and a map before a blur that reads past an edge, what they read is laid out in tiles, and the quad
  that shows a layer applies all of its colour filters
- **Superseded-by:**
  - [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) for the SSAA tile it counts among the pool paths and the targets the graph needs: the tile is deleted, and the multisample attachments are held by a cache of their own, outside the graph (ADR-0454 §3)
  - [ADR-0458](ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md) for §1's owner of `FrameGraph` only: `replay::ReplayResources`, owned by `FramePainter` beside `GpuResources`, replaces `GpuResources` (ADR-0458 §3 M12)
- **Date:** 2026-12-10
- **Supersedes:** [ADR-0414](ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md)
  §3 for the order of the schedule and for where a 2D filter builds its graph;
  [ADR-0428](ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md)
  §2 for the graph a path shadow's passes join and for the tile, now a transient
- **Related:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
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
graph of its own, every path shadow a three-pass graph, and the other filter stages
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
  reader and discarded otherwise.
- Zero heap allocations on a warm frame for lowering, compiling and materializing
  (`warm_frame_allocations`), but for the copy of a backdrop chain of a program or of several steps.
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
while replay keeps its walk and its zero-allocation warm path. What option 5 asks for is met outside the
graph: the four-sample and depth attachments one pass alone touches come from a cache of their own
(ADR-0454 §3, ADR-0542 §2).

### §1 Lowering

`FrameGraph` (`graph/frame.rs`), owned by `replay::ReplayResources` on `FramePainter` beside
`GpuResources` (ADR-0458 §3 M12), lowers `draw_order` once per submit,
before replay. `FrameGraphBuilder::items` walks every `DrawItem` with no wildcard arm, carrying a
`LowerContext { origin, size, attachment, backing }`: the frame's imported attachment at the root
(`FrameAttachment`, whose `backing` is the size of the target texture a backdrop can copy from,
`None` for a view without one), a filter's input or a layer's content transient inside its
`items`, the live surface of a `DrawOp::Spatial`. Each lowered stage gets a `StageId`, written into
the op's `stage` field (`FilterOp`, `PathShadowOp`, `PendingOpacityLayer`, `BackdropOp`), and a
`StagePlan`:

| Stage | Passes declared | Last pass |
|---|---|---|
| Filter | the input (`Render2d`, clears), one `Filter` pass per target of each `ImageFilterPass` (`pass_target_sizes`: a blur's passes and a morphology's, one for a matrix, LUT or resample); the filters one segment shows draw theirs together (§4) | `Composite` reading the last target, writing the context's attachment; replay draws it in the pass of the segment around it where that takes its quad (§4) |
| Path shadow | the `R8Unorm` mask (`Render2d`), the blur across (`Filter`, `R8Unorm`), the blur down (`Filter`, frame format) | `Composite` reading the tile, writing the context's attachment; replay draws it in the pass of the segment around it where that takes its quad (§4) |
| Layer (`OpacityLayer`) | the content cut to the bounds of the layers that share it (`Render2d`, clears); its quad applies its colour filters (§4) | `Composite` reading it, writing the context's attachment; replay draws it in the pass of a segment beside the layer where one takes its quads (§4) |
| Backdrop | on the first read of a group in the attachment, for each run of a chain that serves the group (ADR-0230): the copy of the rect it samples (`Copy` of the attachment) and one `Filter` pass per target of each step of the chain (`pass_target_sizes`, ADR-0468), those of the runs of one capture together (ADR-0230) | `Composite` reading the last target of the run that serves the read, writing the context's attachment; replay draws it in the pass of the segment that follows where that segment took the pane (ADR-0230) |

A stage that writes its context keeps its nested inputs live and orders them before their reader.
A filter whose frame is empty or above `max_texture_dimension_2d`, and a layer
whose bounds miss the attachment, declare nothing, since replay refuses or skips them before it
reads a stage. A backdrop's sizes and its capture point come from `backdrop::Geometry::plan`, and
replay encodes the plan the lowering kept; a read the plan skips or refuses declares nothing.
A group is lowered inside one list of items and region pass: a group inside a layer captures the
layer's content afresh.

```rust
pub(crate) struct FrameGraph {
    graph: RenderGraph,
    bindings: TransientBindings,
    plans: Vec<StagePlan>,
    steps: Vec<Step>,          // Step { pass: PassId, texture: TextureHandle }
    chain: Vec<Range<u32>>,
    pass_slots: Vec<u32>,
    backdrops: Vec<BackdropRun>, // chain, plan, copy and effect steps
    // format, max_extent
}
impl FrameGraph {
    pub(crate) fn lower(&mut self, items: &mut [DrawItem], root: FrameAttachment,
        format: TextureFormat, max_extent: u32,
        pool: &mut TexturePool) -> Result<(), CompileError>;
    pub(crate) fn target(&self, step: Step) -> PassTarget; // { view, texture, ops }
}
```

### §2 Schedule

Edges (`RAW` and `WAW`) are built from each texture's last earlier writer, so they all point
forward, and the compiled schedule is the declaration order with dead passes removed. Liveness
intervals and first-fit aliasing (exact descriptor) run in that order, which is the order replay
encodes. A pass that reads a transient texture with no earlier writer is rejected with
`CompileError::UnwrittenTransient`, and the one cycle left, a pass that reads a texture it
writes, is `CompileError::CycleDetected`.
A `PassKind::Copy` pass writes its texture by `copy_texture_to_texture`; the compiler gives it a
load and a store like any write, and replay clears the copy's target first only where the copy
leaves texels unwritten (a resample's transparent halo).

### §3 Replay

`GpuReplay::replay_filter`, `replay_path_shadows`, `flush_opacity_layer`
and `replay_backdrop` read their plan by `StageId` and encode each pass into
`FrameGraph::target`, whose `ops` come from the compiler. `filters::sheet::StepEncoder` encodes the
passes of a step from its `record::step_plan::StepPlan`, into textures of its own (`apply`) or into the
tiles of a sheet (`apply_sheet`): each kind of step has one function that says what a pass draws with. It
takes a source view and `PassTarget`s and acquires nothing. A path shadow whose
replayed frame differs from the lowered one is a `BUG:` assertion. `ReplayResources` returns the
frame graph's slots (`release_frame_graph`) to `GpuResources`' texture pool once the frame's replay
returns, on every exit.

### §4 Layers, filters and shadows share a pass

A layer, a filter or a path shadow composited over what is there costs the passes of its content and one
for its composite, and the last ends the pass of the draws around it. Three rules take most of that away.

**The segment around a content draws its composite.** What such an item makes reads nothing of the
attachment, so every content is drawn first, and `record::content_place` puts its quads
among the draws of the segment before it and adds the segment after it to that one: a ground, the
layers, the blurred pictures and the shadows on it and what follows are one pass. The runs on both sides
of the quads join like others
([ADR-0488](ADR-0488-a-sealed-segment-draws-each-run-with-the-last-of-its-kind-when-it-meets-no-draw-between-them.md)). Where no segment stands beside a content, one of its own draws it. A content after a pane of glass is
drawn by the segment that draws the pane, past the panes that read nothing drawn and cover none of it. A
content that shows no pixel is prepared, so that its failure is reported, and shown by no segment. A filter
or a mask whose program is refused is withheld at replay: the quad that shows the pixels it covers draws nothing.

The textures of the contents one segment draws are held until it does, which are as many texels as the
attachment has pixels at most, or those of one content (of shadows the tiles are counted, whose sheet may
leave as many empty, or 131 072), beside the shared targets an earlier segment has shown; the content past that begins another segment. So
does one whose shape has no room in the segment's table of clips. One that a mask cuts, as a path or several shapes ask, is a quad of the segment too: its run binds the mask of its
chain, as a run of boxes or text under that clip does. Clips of one shape at one place in a pixel share the texture of their mask, which is kept (ADR-0499 §6).
No segment is joined past the end of a rect of a partial frame. The segment that ends a layer or a filter's input takes the
quads that end its items. Segments with nothing between them, as a group that fades without a target
leaves behind, are joined alike.

A segment whose edges four samples smooth stays apart from one drawn at one sample: a pass has one
sample count, and at four none of its draws is told apart by depth
([ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) §3).

**The quads of modes that need what is under them share a copy.** The blender cannot mix a content under
`Overlay` and its like, nor one under a mode of ADR-0527 that a device with one blend source keeps apart
for its smooth edge. The quad of such a content samples a copy of what is under it and mixes in the shader
(`shaders/texture_reading.wgsl`), in a run of its own kind (`DrawRun::ReadingImage`): the pass ends, the
pixels under the quads of the run are copied, and the pass goes on with the quads and what follows.
A box, a path, a gradient or an image drawn under such a mode is a layer of that draw alone
(`FramePainter::mix_apart`), so it shares a target, a pass and a copy with the layers around it, and counts toward no limit of nested
layers. So is a fill by an image, a
program or a mesh gradient, and one of vertices with a shader, under `Multiply`, which has one blend source on every device, and a program that masks a layer under such a mode.
A path shadow under a mode that must not take coverage as alpha (`shaders::keys::coverage_must_not_fold`) is such a quad as well,
whose texels say how much of each pixel the mixture takes.

`run_order::copy_levels` puts the draws of the segment in the order that takes the fewest copies. In the recorded
one each card of a page is a ground, such a quad and a label on it, and needs a copy of its own. Draws that share no
pixel give the same image in any order, so each draw has a level, the copies taken before it: the highest
level under it, and one more for a quad that reads. None of the quads of a level lies on another, so one copy holds what is
under them all: they are one run, or one for each stretch of neighbours one chain cuts, next to each other
(`RecordedRun::shares_copy`), and a page whose draws are smoothed by coverage needs as many copies as its highest pile of such quads. A run whose draws have several
levels comes apart, which costs a draw call a piece and moves no instance; past 8 pieces it stays one, of the highest
level its draws have. Shapes that
share an edge leave no seam where one pass smooths both, and a copy holds none of its samples: a draw that four
samples smooth has the highest level recorded so far, so two with no reading quad between them share a pass, and a card with
such a ground under such a layer takes a copy of its own as before. Past 1024 draws that wait for a
copy, all that follow wait for the copies of every one before, which bounds the walk.

A copy is one box around the quads where they fill at least half of it, else a box for each. Every run of a
segment copies to the same texture, as large as the largest of them asks. One pipeline mixes by every such
mode, whose number the instance carries. Opaque boxes hide what lies under them up to the first such run
(ADR-0427 §3): the runs after it are drawn in order, since the pass that holds their depth has ended.

A page of 24 cards, each a ground, a layer under a mode of the 13 that read and a label, takes one copy, in place of
24, and three passes: one for the contents of the layers, one for the grounds, and one for the quads and the labels.

**The quad applies the colour filters.** A colour filter reads one texel, so the quad that shows a layer
runs all of the layer's on what it samples, first to last, before the opacity and the clip
(`ImageColoring::of_layer`). One filter, a blend with the matrix after it being one, is drawn by the pipelines of a
filtered image (ADR-0501 §4), and a product that ends the chain joins the tint. Neighbours become one matrix first,
where that shows the same (`joined`): `Modulate`, `DstIn`, `DstOut`, `SrcIn` and `SrcAtop` of a colour are matrices, and
one that makes no channel leave the unit range is multiplied with the next, if that leaves transparency clear. Where the
target may hold colours past 1.0 the filters stay as they are through the first matrix or gamma, which holds them to the range. What is left
of several is a uniform of up to 16 that `shaders/image_source_filters.wgsl` walks, in pipelines of their own, so an
image through one filter pays for no loop. The matrices such a chain starts with, up to eight, are read at fixed places
ahead of the loop, since a read at a place known at run time alone costs a GPU more. The quads' filters count against the
work a frame may ask for, like the passes of an image filter. So
a layer of filters has no pass and no texture but its content, shares a target like one that fades, and 24 such layers
of two matrices take 2 passes, in place of 49. Layers of filters in one another with nothing between are one layer while
one quad has room for the filters of all; past 16 the inner ones are a layer inside.

The matrices that end the chain of an image filter are the quad's too, unless one colours transparent black: the quad
covers what the steps before made, and such a matrix shows past that, so it stays a step and so do those before it.

Rejected: chains drawn into the textures the filters of a segment share, which takes a pass and a second texture of every
layer's size for what the quad reads anyway.

**Layers that share no pixel share a target.** `record::layer_share` runs once the frame is recorded:
the content of a layer is added to that of an earlier one (`DrawSegment::append`), whose target then
holds the regions of both. A content reads nothing of the attachment, so it may be drawn ahead of what lies under the layer.
The quad that shows it stays where the layer stands, with its filter, its opacity, its mode and its clip, and a later
segment may draw it: the frame graph keeps the target until its last quad. So what is drawn between two layers does not
keep them apart. A layer joins one of the latest eight targets that is near enough: the target over both holds
no more pixels than the two and 131 072 more, the price of a pass, and no more than 256 layers. A target lives until its
last quad, whatever passes stand between, so those that wait for a layer hold no more pixels together than the
attachment, or are one: the oldest waits no longer. No layer joins past the end of a rect of a partial frame. A layer is left alone that holds items besides one
segment and the layers, filters and path shadows it shows. What a layer draws past its bounds inside the
attachment or the rect, where a target of its own would cut it, is cut by a scissor before another layer joins it
(`DrawSegment::cut_to`): a picture that covers more than the rounded card it fades in under. A layer inside a card holds no
more than the card, and is cut again when the lists of several cards are joined, for the target they share holds what lies past one of them.
Of two targets whose contents need more clips than one segment's table holds each stays. A gradient looks the
same in a shared one: its noise is that of the pixels of the page (ADR-0525 §4).

**The layers inside them share as well.** A layer drawn into a layer is a target made before the one that shows it, and a
quad of that one's segment. Where layers that share a target hold such layers, their lists are joined with the segments, and
the layers in the joined list share by the same rule, then those inside them. So 24 cards of a page that each hold a layer in a
layer are 3 passes, in place of 49: one for each depth and one for the page. Layers of one card that lie on each other take
a target each, as on a page. What a target is drawn from stands in its own list, so it is made first at every depth. A layer keeps
its inner ones to itself, and its target, where one takes a pass of its own to composite, or where it
holds a pane of glass. One segment shows all the targets of a joined list, so they are held together: they
join only while they hold no more pixels than the target around them, or where a join adds none. Rejected:
moving the inner layers out to the list of the page, where a target would have to be kept ahead of all that shows it by a rule
of its own.

**So do the blurs, maps and path shadows inside them.** Those of a joined list go through their passes in one sheet, or in the next where its inputs
hold an attachment of texels already: the shadows take the sheet of the first, and the filters are held against its inputs
again, with the pictures each holds already (`filter_sheet::share_passes`). 24 fading cards that hold a path shadow or a blur each
are 5 passes. Layers join while the textures such a list makes, those of the layers in it among them, hold no more texels together than the attachment has
pixels, which is the bound for a segment of the page too.

**The picture of a 3D scene, or of a group of cards, is shown in the same way**, texel by texel where it lies on whole pixels
([ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md) §3).
It is no texture of the graph: replay hands it to the segment that shows it, and one lent by the pool goes back once that
segment is drawn. One whose clips leave it no pixel is not drawn at all. A page of six still scenes, whose pictures are kept, is one pass, in place of 13. A scene that is
magnified, turned or moved between pixels is a quad of the segment too, read between its texels and with smooth sides.

**The shadows one segment shows share their passes.** Their tiles lie side by side in a sheet
(`record::shadow_sheet`), in rows of falling height: one pass draws every silhouette, each cut to its tile,
and each of the two blur passes draws all tiles as instances of one draw. A tap past a tile reads zero, so
what lies beside it never shows. Two shadows of one path, of the same map and blur, whose places in a pixel
agree to 1/256 of a texel, are one tile that both show in their colours; each is held against the 32 tiles
before it. Tiles past the device's largest texture take another sheet, and so do those whose shapes are so unlike
that more than half of one sheet, and more than 131 072 texels, would lie empty.

**The filters one segment shows share their passes.** Pictures under chains of blurs, dilations, erosions, colour
matrices and tables of colours, a map of an image filter or the camera of a turned layer (ADR-0437 §2) first among
them where there is one, go through their steps side by side
(`record::filter_sheet`): what they hold is drawn in one pass, in one texture where they fit it, and each
pass of the filters writes one sheet with a tile for every picture, laid out like the shadows' (`record::sheet_layout`).
A tile is a draw of its own, with its pipeline and its uniforms, so pictures of any sigma, tile mode and map share: one
whose filter takes fewer passes is done in the first of them. Past the first pass of a blur the shader clamps its reads
to the tile it reads, as the sampler does at the edge of a texture. A map takes its place in both textures into its
matrix, and reads up to a texel past what its picture holds (four for a cubic): no other picture draws there. The other
steps read whole texels, each less where the source's tile begins, and hold them to that tile.
Three kinds of chain draw their passes by themselves: one with a fragment program, whose code addresses the whole of a
texture; one with a map after another step, which would read past the tile that step wrote; and one with a map before a
blur whose tile mode reads past an edge, where the layer has to end with its texture, so that the map gives the blur a
whole colour to carry on.
What a picture of no other filter blurs has a texture without the
margin a kernel reaches: past it a decal blur reads transparency.

What the filters of a sheet read is laid out in tiles as well (`filter_sheet::pack_inputs`), so pictures on each other
share a texture, and pictures far apart one with little empty in it. Once the lists of the frame are joined, the draws of
each picture are cut to the pixels its filter reads and moved to a tile by whole pixels, with their scissors and the
shapes that cut them (`DrawSegment::append_moved`), as the draws of a kept chunk move when it scrolls. So a tile holds
what the picture's own texture would, within the rounding of an `f32`, and the noise of a gradient, which goes by the pixel.
A segment that has no room for a picture, by its clips or its stops, begins another texture there.
Some keep the place they are drawn at: a picture with items of its own (a group, or a filter in it), one a mask or a hard shape cuts
(or that some device mixes by a mask, as one under `Plus` that a clip cuts),
one that shows a content or reads what is under it, and one that begins more than 2^19 pixels away, where a move rounds by more. Such a one is held against
the four latest inputs, and joins one of up to 256 by the rule of layers, where none draws on a pixel another reads. The pictures of a sheet
hold no more pixels together than the attachment, or are one: of a picture that moves the pixels its filter reads count, of the others the
whole texture, the empty ones between them too. What is left empty between tiles is not counted: the layout keeps it under what they
hold, or the price of a pass, but where a full segment refuses some, whose tiles stay empty. An input of those that stay may
be a quarter longer than the attachment up to 2048 texels, which every device holds, since what comes near a camera is spread past the edges of the window: the picture
past that begins another sheet, which the same segment shows.

A page of 24 cards that fade in is two passes, with the ground under them and the labels between, in
place of 49. One of 24 bubbles with a path shadow each is four, in place of 121, and one of 24 cards blurred by a
sigma of 6 is five, in place of 145: one for what they hold, three for the blur, which leaves the enlargement to the page's
draw (ADR-0506 §3). One of 24 cards turned under a camera is three, in place of 49, one sheet for them all,
since each is drawn as large as it shows (ADR-0437 §2).

Rejected: preparing each content by itself and drawing them all in one pass, which uploads and binds
the arenas of every segment, where one segment has its runs joined
([ADR-0488](ADR-0488-a-sealed-segment-draws-each-run-with-the-last-of-its-kind-when-it-meets-no-draw-between-them.md)); a target for each layer with only the composites
joined, which keeps every texture bound at once; and joining while recording, since a part of the
scene that faults is taken back by its place in the order. One pass kept open over two segments with
arenas of their own was rejected too: every buffer of the second has to be written before the pass
begins, and the runs of the two stay apart. So was a viewport for each picture of a sheet in place of moving its draws,
for the same reason, and letting a sheet hold more texels than the attachment, which pays for the passes in memory.

### Consequences

- Good, because a chain of input, Gaussian blur, colour matrix and dilation declares five textures
  of one size and one of the rows the blur's second pass reads (ADR-0506 §3), and binds two and
  that one (26 928 of 58 140 bytes at 51 by 51 texels); a second such chain in the frame binds
  one texture more, since one segment shows both.
- Good, because a layer binds one texture however many colour filters it has
  (`fading_24px_icon_in_4k_window_sizes_offscreen_to_content_while_src_keeps_region`), and a layer over a backdrop blur and an
  image filter binds 54 400 of 96 016 declared bytes, where the pool path held 64 804 at its peak.
- Good, because no offscreen stage chooses a load or a store: every transient's first write clears
  and a write nothing reads later is discarded.
- Neutral, because `PassKind::Copy` is back on the graph for a backdrop's copy.
- Bad, because packing matches exact descriptors: chains of different sizes in one frame share no
  slot (a frame of two chains and a filtered path shadow binds 123 474 of 238 422 bytes).
- Bad, because clip masks and the copy a blend reads still take pool textures
  ([gaps](../gaps.md)).

### Confirmation

- `painter::tests::frame_graph::a_frame_lowers_every_filter_and_shadow_onto_one_aliased_graph`:
  three filters and a nested path shadow lower onto one graph; two sibling chains of one size bind
  the same slots but for the texture held for the segment, and the shadow's passes stay inside its filter's input interval, compositing into
  that input.
- `painter::tests::frame_graph::layers_and_a_draw_that_reads_them_lower_onto_one_aliased_graph`:
  two sibling layers of one size, a draw between them and each over a nested layer of two gamma filters, bind the same slots; the nested
  layer composites into its parent's content inside that content's interval; a segment draws the
  draw under `Darken` over what it reads.
- `painter::tests::frame_graph::backdrop_reads_lower_onto_one_aliased_graph`: a group's first read
  copies the attachment, two reads side by side show parts of one run, and a read inside a layer
  copies the layer's content.
- `painter::tests::frame_graph::whole_frame_aliasing_binds_under_half_of_a_chains_declared_bytes`,
  `fading_24px_icon_in_4k_window_sizes_offscreen_to_content_while_src_keeps_region` and
  `a_layer_over_a_backdrop_and_an_image_filter_binds_less_than_the_pool_path`: the numbers above.
- `painter::tests::frame_graph::an_intermediate_is_stored_only_for_a_later_reader`, and the same
  assertion in each test above: every transient write stores if and only if a later pass reads
  it, and its first write clears.
- `graph::tests::synthesizes_tbdr_discard_and_aliases_disjoint_transients`: a colour output no later pass
  reads is discarded; `graph::tests::a_transient_drawn_over_is_kept_and_loaded_not_cleared`.
- `warm_frame_allocations` drives `testing::measure_warm_render_graph` through `FrameGraph::begin`,
  a nested path shadow, a three-stage chain, a layer with two filters and `finish`: no allocation.
- `painter::tests::layer_share`: sixty frames of layers on and beside each other, with every kind of draw in
  them, look as they do with a target and a pass for each; a page of 24 is one target and one segment.
- `painter::tests::reading_quads`: a page of layers, or of single draws, under modes that read is three passes and one copy, layers on each other
  read one another, and filters, nested layers and shadows under such a mode, among opaque boxes too, look as they do
  with a pass for each.
- `painter::tests::layer_coloring`: every filter a quad applies shows what a pass shows, under no clip, a rounded
  one and a turned one; a page of eight layers of other filters is two passes.
- `painter::tests::shown_contents`: sixty frames of path shadows, filters and panes on each other look as they do with
  passes for each; a page of 24 shadows is one sheet, and four passes. `record::shadow_sheet::tests`: tiles lie
  apart and fill their sheet.
- `tests::path_shadow_readback`, the filter, colour-matrix, layer-blend and layer-effect readback
  suites and `tests::damage_readback` (grouped backdrops) read the moved encoders' pixels.

## Pros and cons of the options

### 1. A graph per effect

- Good, because each helper is self-contained.
- Bad, because no graph sees two stages, so nothing aliases across them, and the stages outside a
  graph pick their own load and store.

### 2. One frame graph lowered before replay

- Good, because the compiler sees the frame's intermediates and replay's walk is unchanged.
- Good, because the graph's capacities, plans and steps are retained, so a warm frame allocates
  nothing but the copy of a backdrop chain of a program or of several steps; Filament rebuilds its
  graph every frame the same way.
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
- Neutral, because no stage on the graph has such a target.

## More information

The pool path's high-water mark for a stage was the input, the stage's intermediate and its output;
the frame graph binds two textures for the whole chain. Aliasing textures of different sizes onto
one allocation (size classes, or heaps with placed resources) is not available through wgpu and is
listed in [gaps](../gaps.md).
