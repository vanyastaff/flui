//! The frame's 2D offscreen [`RenderGraph`] (ADR-0429).
//!
//! Before replay encodes anything, [`FrameGraph::lower`] walks the recorded
//! draw order, nested layers, filter inputs and live 3D surfaces' 2D items
//! included, and declares the offscreen stages of every `DrawItem::Backdrop`
//! (the copies and effect chains of its group), `DrawItem::Filter`,
//! `DrawItem::PathShadow`, `DrawItem::OpacityLayer` (its content and its
//! layer filter chain) and `DrawItem::AdvancedShape` (its foreground) on one
//! graph: each stage's transients, the passes that write and read them, and
//! the composite that writes the attachment the item draws into. One compile
//! then gives every transient its interval in the frame's pass order and packs
//! them onto [`TexturePool`] slots, so the textures of one item reuse those of
//! an earlier item, and one materialize acquires the slots.
//!
//! Outside this graph: the attachments one pass alone touches live in
//! [`PassAttachments`](crate::resources::pass_attachments::PassAttachments)
//! (ADR-0454 §3); clip masks ([`clip_mask`](crate::replay::clip_mask)),
//! isolated coverage scratch, an advanced blend's backdrop copy and the live 2D
//! surfaces of a 3D scene take [`TexturePool`] textures directly; and a 3D
//! scene plans its own passes ([`scene3d`](crate::replay::scene3d), ADR-0542).
//!
//! The lowering writes a [`StageId`] into each op it lowered; replay finds the
//! op's textures and attachment operations through it and encodes the passes
//! in declaration order, the order the schedule keeps. The bindings go back to
//! the pool once the frame's replay returns, on every exit.

use std::ops::Range;

use flui_foundation::geometry::Rect;
use smallvec::{SmallVec, smallvec};

use super::{
    PassId, PassKind, RenderGraph, TextureHandle, TransientBindings, TransientTextureDesc,
    compile::CompileError,
};
use crate::{
    pixel_space::AttachmentOrigin,
    record::{
        backdrop_plan as backdrop,
        backdrop_share::SharedRuns,
        blur_plan::{BlurPlan, MAX_PASSES, Texels},
        clip_chain::pixels_centred_in,
        command_ir::{
            AdvancedShapeOp, BackdropOp, ChainStep, DrawItem, ExternalSource, FilterFrame,
            FilterOp, ImageFilterPass, LayerFilterChain, PendingOpacityLayer, SealedSegment,
            ShownBackdrop, ShownContent, blur_kernel,
        },
        filter_sheet::{
            FilterTile, PassPlace, SharedPasses, SharesPasses, SheetInput, TilePlan, filters_of,
        },
        morph_plan::MorphPlan,
        shadow_sheet::{self, SheetTile},
        sheet_layout,
        spatial::IsolatedSurface,
        stage_geometry::{ShadowTile, fused_pass_count, tight_attachment_bounds},
        texel_map::TexelMap,
    },
    resources::texture_pool::TexturePool,
};

/// The format of a path shadow's coverage mask and first blur pass.
pub(crate) const COVERAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub(crate) use crate::record::command_ir::StageId;

/// One pass of a stage and the texture it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pass: PassId,
    texture: TextureHandle,
}

impl Step {
    /// The texture this step's pass writes.
    pub(crate) fn texture(self) -> TextureHandle {
        self.texture
    }
}

/// A texture a pass writes and the operations the schedule gave the write.
#[derive(Clone, Debug)]
pub(crate) struct PassTarget {
    pub(crate) view: wgpu::TextureView,
    pub(crate) texture: wgpu::Texture,
    pub(crate) ops: wgpu::Operations<wgpu::Color>,
}

impl PassTarget {
    /// A pooled texture a test writes once outside the frame graph: its pass
    /// clears the texels an earlier frame left and stores the result.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pooled(texture: &crate::resources::texture_pool::PooledTexture) -> Self {
        Self {
            view: texture.view().clone(),
            texture: texture.texture().clone(),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        }
    }
}

/// The attachment a frame's items draw into at the root of its lowering.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameAttachment {
    /// Its first pixel in root space.
    pub(crate) origin: AttachmentOrigin,
    /// The viewport the frame draws, in pixels.
    pub(crate) size: (u32, u32),
    /// The texels of its texture when a backdrop read can copy from it
    /// (`replay::backdrop_backing`), which can differ from `size` while a
    /// surface resizes; `None` when it cannot back a copy.
    pub(crate) backing: Option<(u32, u32)>,
}

/// The attachment a run of items draws into while it is lowered.
#[derive(Clone, Copy, Debug)]
struct LowerContext {
    origin: AttachmentOrigin,
    size: (u32, u32),
    attachment: TextureHandle,
    /// The texels of the attachment's texture a backdrop read copies from.
    backing: Option<(u32, u32)>,
}

impl LowerContext {
    /// What its backdrop reads copy from, on a device whose textures are at
    /// most `max_extent` texels on a side.
    fn for_backdrops(self, max_extent: u32) -> backdrop::Attachment {
        backdrop::Attachment {
            origin: self.origin,
            size: self.size,
            backing: self.backing,
            max_extent,
        }
    }
}

#[derive(Clone, Debug)]
enum StagePlan {
    Filter {
        input: Step,
        /// One range of `steps` per entry of the op's `passes`.
        chain: Range<u32>,
    },
    PathShadows {
        /// The attachment origin and size the tiles were cut by.
        attachment: (AttachmentOrigin, (u32, u32)),
        tiles: Range<u32>,
        sheets: Range<u32>,
    },
    Sheet {
        /// What the filters of a sheet read first, in `FrameGraph::sheet_inputs`.
        inputs: Range<u32>,
        tiles: Range<u32>,
        sheets: Range<u32>,
    },
    Layer {
        /// The pass the layer's content draws in and its texture.
        content: Step,
        /// One step of `steps` per entry of the layer's filter chain.
        filters: Range<u32>,
    },
    Foreground {
        /// The pass an advanced shape's geometry draws in and its texture.
        content: Step,
    },
    Backdrop {
        /// The runs whose backdrop this read captures: its group's in the
        /// attachment, on the first of them.
        makes: Range<u32>,
        /// The passes that blur the first of them together, where they share.
        blurs: Option<StageId>,
        /// What the read shows, when it writes.
        shows: Option<ShownBackdrop>,
    },
}

/// The texture a segment draws the quads of a content from.
#[derive(Clone, Copy, Debug)]
struct ContentTexture {
    step: Step,
    /// The root pixels it holds.
    holds: TexelMap,
}

/// One texture of the tiles of path shadows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShadowSheet {
    pub(crate) size: (u32, u32),
    /// Its mask, its first blur, and the second, which writes the texture that shows.
    pub(crate) steps: [Step; 3],
}

/// One texture that a pass of several filters writes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PassSheet {
    step: Step,
    /// Which pass of the filters it is.
    pub(crate) pass: u32,
    pub(crate) size: (u32, u32),
}

/// The filters drawn together as one stage.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SheetStage<'a> {
    pub(crate) inputs: &'a [Step],
    pub(crate) tiles: &'a [FilterTile],
    /// The textures of the passes, in the order of the passes.
    pub(crate) sheets: &'a [PassSheet],
}

impl PassSheet {
    pub(crate) fn step(self) -> Step {
        self.step
    }
}

/// Room to lay out the filters of one stage in. Empty between stages, but for `order` and `places`.
#[derive(Default, Debug)]
struct SheetLayout {
    order: Vec<u32>,
    sizes: Vec<(u32, u32)>,
    tiles: Vec<FilterTile>,
    places: Vec<PassPlace>,
    reads: Vec<TextureHandle>,
    /// The texture of each input.
    inputs: Vec<Step>,
    /// The filter that draws each input, and where it begins, of a sheet of filters.
    holders: Vec<(ShownContent, AttachmentOrigin)>,
    /// The texels of the last pass of each tile, and once the passes are laid out what holds them.
    holds: Vec<TexelMap>,
    made: Vec<(Step, TexelMap)>,
    /// The content each tile is of a sheet of filters.
    contents: Vec<ShownContent>,
}

/// Room to lay out the shadows of one plan in. Empty between plans, but for `order`.
#[derive(Default, Debug)]
struct ShadowLayout {
    order: Vec<u32>,
    sizes: Vec<(u32, u32)>,
    /// Each content a segment shows, the tile of its own, and the place of the one it shows.
    shown: Vec<(ShownContent, ShadowTile, usize)>,
}

/// A read of the group being lowered.
#[derive(Clone, Copy, Debug)]
struct GroupMember {
    item: usize,
    /// The filter it was added to the group's runs as, what it writes, when it writes, and what a
    /// pane of glass reads.
    shows: Option<(usize, Rect<f64>, Option<Rect<f64>>)>,
}

/// One copy of a backdrop and a run of a filter chain over it, which one
/// read or several of a group show parts of.
#[derive(Clone, Debug)]
pub(crate) struct BackdropRun {
    pub(crate) chain: SmallVec<[ImageFilterPass; 1]>,
    pub(crate) draw: backdrop::Draw,
    /// The copy of what the chain reads of the attachment.
    copy: Step,
    /// The frame's steps the chain writes, in order.
    effect: Range<u32>,
    /// The root pixels its last texture holds, once replay encoded it, or from the lowering on where it shares
    /// its blur.
    pub(crate) holds: Option<TexelMap>,
    /// The texture of its blur, where it is drawn with those of others (`FrameGraphBuilder::capture`).
    blurred: Option<Step>,
}

impl BackdropRun {
    /// Whether its blur is drawn by passes it shares with others.
    pub(crate) fn shares_its_blur(&self) -> bool {
        self.blurred.is_some()
    }
}

/// The frame's render graph, its lowering plans and its bound textures.
///
/// Every `Vec` keeps its capacity across frames, so lowering, compiling and
/// materializing a warm frame allocate nothing, but for a copy of a backdrop chain that holds a
/// program or several steps.
#[derive(Default, Debug)]
pub(crate) struct FrameGraph {
    graph: RenderGraph,
    bindings: TransientBindings,
    plans: Vec<StagePlan>,
    steps: Vec<Step>,
    chain: Vec<Range<u32>>,
    /// `PassId` to its index in the compiled schedule; `u32::MAX` when culled.
    pass_slots: Vec<u32>,
    format: Option<wgpu::TextureFormat>,
    max_extent: u32,
    /// Leaves each pane of glass and each layer passes of its own where it stands, to compare with.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) keeps_composites_apart: bool,
    /// The textures of the contents that segments draw, by their number.
    shown_contents: Vec<Option<ContentTexture>>,
    /// The textures the segment being lowered shows. Empty between segments.
    held: Vec<TextureHandle>,
    /// The tiles of the path shadows of the frame, and the textures they lie in.
    shadow_tiles: Vec<SheetTile>,
    shadow_sheets: Vec<ShadowSheet>,
    shadow_layout: ShadowLayout,
    /// The filters of the frame that share passes, what they read first, and the textures they lie in.
    filter_tiles: Vec<FilterTile>,
    sheet_inputs: Vec<Step>,
    pass_sheets: Vec<PassSheet>,
    /// One for each sheet whose pictures hold another, the outer ones taken while an inner one is lowered.
    sheet_layouts: Vec<SheetLayout>,
    /// The runs of the frame's backdrop chains.
    backdrops: Vec<BackdropRun>,
    /// The runs of the group being lowered and its reads. Empty between groups.
    runs: SharedRuns,
    members: Vec<GroupMember>,
}

impl FrameGraph {
    /// Lowers `items`, which draw into `root` in `format`, compiles the frame
    /// graph and acquires its slots from `pool`.
    ///
    /// The bindings held from an earlier frame go back to `pool` first.
    pub(crate) fn lower(
        &mut self,
        items: &mut [DrawItem],
        root: FrameAttachment,
        format: wgpu::TextureFormat,
        max_extent: u32,
        pool: &mut TexturePool,
    ) -> Result<(), CompileError> {
        let mut builder = self.begin(format, max_extent);
        let attachment = builder.frame.graph.import_texture("Frame Attachment", true);
        builder.items(
            items,
            None,
            LowerContext {
                origin: root.origin,
                size: root.size,
                attachment,
                backing: root.backing,
            },
        );
        self.finish(pool)
    }

    /// Whether panes of glass and layers are drawn in the pass of the segment they stand under, and
    /// layers share targets.
    #[cfg_attr(
        not(all(test, feature = "testing")),
        expect(clippy::unused_self, reason = "only a test parts the two routes")
    )]
    pub(crate) fn joins_composites(&self) -> bool {
        #[cfg(all(test, feature = "testing"))]
        let keeps_apart = self.keeps_composites_apart;
        #[cfg(not(all(test, feature = "testing")))]
        let keeps_apart = false;
        !keeps_apart
    }

    /// Clears the previous frame's graph and plans and returns the builder
    /// that declares this frame's stages.
    pub(crate) fn begin(
        &mut self,
        format: wgpu::TextureFormat,
        max_extent: u32,
    ) -> FrameGraphBuilder<'_> {
        self.bindings.release();
        self.graph.reset();
        self.plans.clear();
        self.steps.clear();
        self.chain.clear();
        self.pass_slots.clear();
        self.backdrops.clear();
        self.shown_contents.clear();
        self.shadow_tiles.clear();
        self.shadow_sheets.clear();
        self.filter_tiles.clear();
        self.sheet_inputs.clear();
        self.pass_sheets.clear();
        self.format = Some(format);
        self.max_extent = max_extent;
        FrameGraphBuilder { frame: self }
    }

    /// Compiles the declared stages and acquires the aliased slots from `pool`.
    pub(crate) fn finish(&mut self, pool: &mut TexturePool) -> Result<(), CompileError> {
        self.graph.compile()?;
        let (textures, schedule) = self.graph.textures_and_schedule();
        self.pass_slots.clear();
        self.pass_slots.resize(self.graph.pass_count(), u32::MAX);
        for (index, pass) in schedule.passes.iter().enumerate() {
            self.pass_slots[pass.id.0 as usize] = index as u32;
        }
        self.bindings.materialize(textures, schedule, pool);
        Ok(())
    }

    /// Gives back every bound texture and what the backdrop chains hold.
    pub(crate) fn release(&mut self) {
        self.backdrops.clear();
        self.shown_contents.clear();
        self.shadow_tiles.clear();
        self.shadow_sheets.clear();
        self.filter_tiles.clear();
        self.sheet_inputs.clear();
        self.pass_sheets.clear();
        self.bindings.release();
    }

    /// Holds `texture` as a bound texture of the frame, as a replay that
    /// unwound before the frame's release leaves it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold(&mut self, texture: crate::resources::texture_pool::PooledTexture) {
        self.bindings.hold(texture);
    }

    /// The compiled graph, for tests that read its schedule and aliasing.
    #[cfg(feature = "testing")]
    pub(crate) fn graph(&self) -> &RenderGraph {
        &self.graph
    }

    /// How many physical pooled textures the graph currently holds bound.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn bound_count(&self) -> usize {
        self.bindings.physical_count()
    }

    fn plan(&self, stage: Option<StageId>) -> &StagePlan {
        let stage = stage.expect("BUG: replay meets only ops the frame lowering reached");
        &self.plans[stage.0 as usize]
    }

    /// The texture `step` writes and the operations its pass was scheduled
    /// with.
    pub(crate) fn target(&self, step: Step) -> PassTarget {
        let texture = self
            .bindings
            .get(step.texture)
            .expect("BUG: every transient a lowered stage writes is materialized");
        let slot = self.pass_slots[step.pass.0 as usize];
        let (_, schedule) = self.graph.textures_and_schedule();
        let attachment = schedule
            .passes
            .get(slot as usize)
            .and_then(|pass| pass.color_attachments.first())
            .expect("BUG: a lowered stage's pass reaches an exported attachment");
        PassTarget {
            view: texture.view().clone(),
            texture: texture.texture().clone(),
            ops: wgpu::Operations {
                load: attachment.load,
                store: attachment.store,
            },
        }
    }

    /// The input pass of the filter lowered as `stage` and the steps of each
    /// of its passes, in the op's order.
    pub(crate) fn filter(&self, stage: Option<StageId>) -> (Step, FilterSteps<'_>) {
        let StagePlan::Filter { input, chain } = self.plan(stage) else {
            panic!("BUG: a filter op's stage is a filter plan");
        };
        let ranges = &self.chain[chain.start as usize..chain.end as usize];
        (
            *input,
            FilterSteps {
                steps: &self.steps,
                ranges,
            },
        )
    }

    /// The filters that share passes, lowered as `stage`.
    pub(crate) fn sheet(&self, stage: Option<StageId>) -> SheetStage<'_> {
        let StagePlan::Sheet {
            inputs,
            tiles,
            sheets,
        } = self.plan(stage)
        else {
            panic!("BUG: the stage of filters that share passes is a plan of a sheet");
        };
        SheetStage {
            inputs: &self.sheet_inputs[inputs.start as usize..inputs.end as usize],
            tiles: &self.filter_tiles[tiles.start as usize..tiles.end as usize],
            sheets: &self.pass_sheets[sheets.start as usize..sheets.end as usize],
        }
    }

    /// The tiles of the path shadows lowered as `stage` and the sheets they lie in; none where no pixel
    /// of them shows.
    ///
    /// Replay passes the attachment it draws into: the lowering cut the tiles
    /// by the one it tracked, and the two are the same attachment.
    pub(crate) fn path_shadows(
        &self,
        stage: Option<StageId>,
        attachment: (AttachmentOrigin, (u32, u32)),
    ) -> (&[SheetTile], &[ShadowSheet]) {
        let StagePlan::PathShadows {
            attachment: lowered,
            tiles,
            sheets,
        } = self.plan(stage)
        else {
            panic!("BUG: a path shadow op's stage is a path shadow plan");
        };
        assert_eq!(
            *lowered, attachment,
            "BUG: the frame lowering tracks the attachment replay draws a path shadow into"
        );
        (
            &self.shadow_tiles[tiles.start as usize..tiles.end as usize],
            &self.shadow_sheets[sheets.start as usize..sheets.end as usize],
        )
    }

    /// The content step of the layer lowered as `stage` and the steps of its
    /// filter chain, one per filter in the layer's order.
    pub(crate) fn layer(&self, stage: Option<StageId>) -> (Step, &[Step]) {
        let StagePlan::Layer {
            content, filters, ..
        } = self.plan(stage)
        else {
            panic!("BUG: an opacity layer's stage is a layer plan");
        };
        (
            *content,
            &self.steps[filters.start as usize..filters.end as usize],
        )
    }

    /// The step that writes the texture `source` shows and the root pixels it holds; `None` for an
    /// application's texture, and where the frame made none: a content outside the attachment, or a
    /// chain that failed closed.
    pub(crate) fn shown(&self, source: &ExternalSource) -> Option<(Step, TexelMap)> {
        match source {
            ExternalSource::Application(..) => None,
            ExternalSource::Backdrop(shown) => {
                let run = &self.backdrops[shown.run as usize];
                Some((self.filtered(run), run.holds?))
            }
            ExternalSource::Content(content, _) => {
                let shown = (*self.shown_contents.get(content.0 as usize)?)?;
                Some((shown.step, shown.holds))
            }
        }
    }

    /// Has what shows `content` draw nothing: its chain failed closed.
    pub(crate) fn withhold(&mut self, content: ShownContent) {
        if let Some(shown) = self.shown_contents.get_mut(content.0 as usize) {
            *shown = None;
        }
    }

    /// The runs the backdrop read lowered as `stage` captures the backdrop
    /// of, and what it shows when it writes.
    pub(crate) fn backdrop(
        &self,
        stage: StageId,
    ) -> (Range<u32>, Option<StageId>, Option<ShownBackdrop>) {
        let StagePlan::Backdrop {
            makes,
            blurs,
            shows,
        } = self.plan(Some(stage))
        else {
            panic!("BUG: a backdrop op's stage is a backdrop plan");
        };
        (makes.clone(), *blurs, *shows)
    }

    /// Lends the frame's runs of backdrop chains to replay, which gives them back by
    /// [`Self::return_backdrops`].
    pub(crate) fn lend_backdrops(&mut self) -> Vec<BackdropRun> {
        std::mem::take(&mut self.backdrops)
    }

    /// Takes back the runs [`Self::lend_backdrops`] lent, each with what it holds.
    pub(crate) fn return_backdrops(&mut self, runs: Vec<BackdropRun>) {
        self.backdrops = runs;
    }

    /// The frame's run `run` of a backdrop chain.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn backdrop_run(&self, run: u32) -> &BackdropRun {
        &self.backdrops[run as usize]
    }

    /// The step that copies what `run` reads, and the steps its chain writes,
    /// in order.
    pub(crate) fn backdrop_steps(&self, run: &BackdropRun) -> (Step, &[Step]) {
        (
            run.copy,
            &self.steps[run.effect.start as usize..run.effect.end as usize],
        )
    }

    /// The step that writes the last texture of `run`.
    fn filtered(&self, run: &BackdropRun) -> Step {
        run.blurred.unwrap_or_else(|| {
            let (copy, effect) = self.backdrop_steps(run);
            effect.last().copied().unwrap_or(copy)
        })
    }

    /// Whether `step`'s pass survived culling.
    #[cfg(all(test, feature = "testing"))]
    fn is_scheduled(&self, step: Step) -> bool {
        self.pass_slots
            .get(step.pass.0 as usize)
            .is_some_and(|&slot| slot != u32::MAX)
    }

    /// The step an advanced shape lowered as `stage` draws its foreground in.
    pub(crate) fn foreground(&self, stage: Option<StageId>) -> Step {
        let StagePlan::Foreground { content } = self.plan(stage) else {
            panic!("BUG: an advanced shape's stage is a foreground plan");
        };
        *content
    }
}

/// The steps of a lowered filter's passes, one slice per pass.
pub(crate) struct FilterSteps<'a> {
    steps: &'a [Step],
    ranges: &'a [Range<u32>],
}

impl FilterSteps<'_> {
    /// The steps of the op's pass at `index`: none for an identity pass.
    pub(crate) fn pass(&self, index: usize) -> &[Step] {
        let range = &self.ranges[index];
        &self.steps[range.start as usize..range.end as usize]
    }
}

/// Declares one frame's stages on its [`FrameGraph`]: the lowering pass.
pub(crate) struct FrameGraphBuilder<'a> {
    frame: &'a mut FrameGraph,
}

impl FrameGraphBuilder<'_> {
    fn format(&self) -> wgpu::TextureFormat {
        self.frame
            .format
            .expect("BUG: a builder exists only after FrameGraph::begin sets the format")
    }

    fn transient(
        &mut self,
        label: &'static str,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> TextureHandle {
        self.frame.graph.create_transient(
            label,
            TransientTextureDesc {
                width: size.0.max(1),
                height: size.1.max(1),
                format,
            },
        )
    }

    /// One filter pass reading `source` into a new transient of `size`.
    fn filter_step(
        &mut self,
        label: &'static str,
        source: TextureHandle,
        size: (u32, u32),
    ) -> Step {
        let format = self.format();
        let texture = self.transient(label, size, format);
        let pass = self.frame.graph.add_pass(label, PassKind::Filter, |pass| {
            pass.read(source)
                .write_color(texture, Some(wgpu::Color::TRANSPARENT));
        });
        self.frame.steps.push(Step { pass, texture });
        Step { pass, texture }
    }

    /// Lowers the items that draw into the attachment of `context`. A
    /// backdrop group is lowered inside one list: no other attachment reads
    /// what it captured.
    ///
    /// `tail` is the segment drawn after them, which takes the panes that end them.
    fn items(
        &mut self,
        items: &mut [DrawItem],
        tail: Option<&mut SealedSegment>,
        context: LowerContext,
    ) {
        for item in &mut *items {
            match item {
                DrawItem::Backdrop(op) => op.stage = None,
                DrawItem::Segment(segment) => segment.take_back_beneath(),
                _ => {}
            }
        }
        for at in 0..items.len() {
            match &mut items[at] {
                DrawItem::Backdrop(_) => self.backdrop(items, at, context),
                DrawItem::Filter(op) => match op.shares_passes() {
                    SharesPasses::No => self.filter(op, context),
                    SharesPasses::First => self.filter_sheet(items, at, context),
                    SharesPasses::DrawnBefore => {}
                },
                DrawItem::PathShadow(_) => self.path_shadow(items, at, context),
                DrawItem::OpacityLayer(layer) => self.layer(layer, context),
                DrawItem::AdvancedShape(op) => self.advanced_shape(op, context),
                DrawItem::Spatial(op) => {
                    for surface in op.payload.surfaces_mut() {
                        self.surface(surface);
                    }
                }
                DrawItem::Segment(_) => {
                    let (before, rest) = items.split_at_mut(at);
                    if let [DrawItem::Segment(segment), ..] = rest {
                        self.show_beneath(before, segment, context);
                    }
                }
            }
        }
        if let Some(tail) = tail {
            tail.take_back_beneath();
            self.show_beneath(items, tail, context);
        }
    }

    /// Has `segment` draw what the panes of glass that end `items` show, under its own draws and in
    /// its pass, in place of a pass for each. A pane that captures the backdrop of its group reads what
    /// was drawn before it, so nothing earlier goes past it. The contents among them draw in no pass of
    /// `items`.
    fn show_beneath(
        &mut self,
        items: &[DrawItem],
        segment: &mut SealedSegment,
        context: LowerContext,
    ) {
        let mut held = std::mem::take(&mut self.frame.held);
        // Of any other backing the composite is laid out on its own.
        if self.frame.joins_composites() && context.backing == Some(context.size) {
            self.show_panes(items, segment, &mut held);
        }
        self.hold_until_drawn(segment, &mut held, context.attachment);
        held.clear();
        self.frame.held = held;
    }

    /// The part of [`Self::show_beneath`] that is of the panes. Adds the textures they show to `held`.
    fn show_panes(
        &mut self,
        items: &[DrawItem],
        segment: &mut SealedSegment,
        held: &mut Vec<TextureHandle>,
    ) {
        let plans = &self.frame.plans;
        let mut reads_what_is_drawn = false;
        let panes = (items.iter().rev())
            .filter(|item| !item.is_shown_by_a_segment())
            .map_while(|item| match item {
                DrawItem::Backdrop(op) if !op.ends_a_rect => Some(op),
                _ => None,
            });
        let beneath = panes.clone().map_while(|op| {
            if reads_what_is_drawn {
                return None;
            }
            let StagePlan::Backdrop { makes, shows, .. } = &plans[op.stage?.0 as usize] else {
                return None;
            };
            reads_what_is_drawn = !makes.is_empty();
            Some((op, (*shows)?))
        });
        let taken = segment.show_beneath(beneath);
        for op in panes.take(taken) {
            if let Some(StageId(stage)) = op.stage
                && let StagePlan::Backdrop { shows, .. } = &mut self.frame.plans[stage as usize]
                && let Some(shown) = shows.take()
            {
                let run = &self.frame.backdrops[shown.run as usize];
                let texture = self.frame.filtered(run).texture;
                if !held.contains(&texture) {
                    held.push(texture);
                }
            }
        }
    }

    /// Declares the read that keeps `textures`, and that of each content `segment` draws, from being drawn
    /// over until it is.
    fn hold_until_drawn(
        &mut self,
        segment: &SealedSegment,
        textures: &mut Vec<TextureHandle>,
        attachment: TextureHandle,
    ) {
        for image in &*segment.external_images {
            if let ExternalSource::Content(content, _) = image.texture
                && let Some(Some(shown)) = self.frame.shown_contents.get(content.0 as usize)
                && textures.last() != Some(&shown.step.texture)
            {
                textures.push(shown.step.texture);
            }
        }
        self.read_together(textures, attachment);
    }

    /// Declares a pass into `attachment` that reads `textures`, where there are any.
    pub(crate) fn read_together(&mut self, textures: &[TextureHandle], attachment: TextureHandle) {
        if !textures.is_empty() {
            self.frame
                .graph
                .add_pass("Textures Of A Segment", PassKind::Composite, |pass| {
                    for &texture in textures {
                        pass.read(texture);
                    }
                    pass.write_color(attachment, None);
                });
        }
    }

    /// A backdrop read shows its part of the run of its chain that serves it
    /// ([`Self::capture`]), composited into the attachment. A read that
    /// replay refuses or skips before its capture point declares nothing.
    fn backdrop(&mut self, items: &mut [DrawItem], at: usize, context: LowerContext) {
        if backdrop_op(items, at).is_some_and(|op| op.stage.is_none()) {
            self.capture(items, at, context);
        }
        let Some(stage) = backdrop_op(items, at).and_then(|op| op.stage) else {
            return;
        };
        let StagePlan::Backdrop {
            shows: Some(shown), ..
        } = &self.frame.plans[stage.0 as usize]
        else {
            return;
        };
        let filtered = self
            .frame
            .filtered(&self.frame.backdrops[shown.run as usize]);
        self.frame
            .graph
            .add_pass("Backdrop Composite", PassKind::Composite, |pass| {
                pass.read(filtered.texture)
                    .write_color(context.attachment, None);
            });
    }

    /// Lowers the backdrop read `items[first]` and the later ones of its group
    /// in its attachment and region pass, whose backdrop it captures
    /// (ADR-0230): the runs that serve them all ([`SharedRuns`]) copy
    /// what they read from the attachment here and filter it, each into the
    /// targets its plan sizes, before a later item draws over it.
    fn capture(&mut self, items: &mut [DrawItem], first: usize, context: LowerContext) {
        let mut runs = std::mem::take(&mut self.frame.runs);
        let mut members = std::mem::take(&mut self.frame.members);
        let attachment = context.for_backdrops(self.frame.max_extent);
        let op_of = |at: usize| {
            backdrop_op(items, at).expect("BUG: a run is added for a backdrop read alone")
        };
        let leader = op_of(first);
        let last = match leader.group {
            Some(_) => items.len(),
            None => first + 1,
        };
        for at in first..last {
            let Some(op) = backdrop_op(items, at)
                .filter(|op| op.is_in_the_group_of(leader) && op.stage.is_none())
            else {
                continue;
            };
            let Ok(backdrop::Plan::Planned(geometry)) = backdrop::Geometry::plan(op, attachment)
            else {
                if at == first {
                    break;
                }
                continue;
            };
            members.push(GroupMember {
                item: at,
                shows: geometry.draw.and_then(|draw| {
                    let reads = op.lens.is_some().then_some(draw.output);
                    let output = draw.output.intersect(&geometry.shown)?;
                    Some((runs.add(at, draw, attachment, op_of), output, reads))
                }),
            });
        }
        let made = self.frame.backdrops.len() as u32;
        // What they copy is there until the first pass of all: the attachment's texels at the most.
        let max_extent = self.frame.max_extent;
        let mut room = f64::from(context.size.0) * f64::from(context.size.1);
        let shares = runs.put_first(|run| {
            let (width, height) = run.draw.copy.dim;
            let texels = f64::from(width) * f64::from(height);
            let joins = texels <= room
                && lone_blur(&op_of(run.item).chain, &run.draw, max_extent).is_some();
            room -= if joins { texels } else { 0.0 };
            joins
        });
        let shares = if shares > 1 { shares } else { 0 };
        let mut blurs = None;
        runs.settle(made, |run| {
            let at = self.frame.backdrops.len() - made as usize;
            let chain = &op_of(run.item).chain;
            self.run(chain, run.draw, context.attachment, at < shares);
            if at + 1 == shares {
                blurs = Some(self.blurred_runs(made as usize, shares));
            }
        });
        let mut makes = made..self.frame.backdrops.len() as u32;
        for GroupMember { item, shows } in members.drain(..) {
            let shows = shows.map(|(filter, output, reads)| ShownBackdrop {
                run: runs.place(filter),
                output: pixels_centred_in(output),
                reads,
            });
            let makes = std::mem::replace(&mut makes, 0..0);
            let stage = self.push_plan(StagePlan::Backdrop {
                makes,
                blurs: blurs.take(),
                shows,
            });
            if let DrawItem::Backdrop(op) = &mut items[item] {
                op.stage = Some(stage);
            }
        }
        runs.clear();
        self.frame.runs = runs;
        self.frame.members = members;
    }

    /// Declares the copies of the first `count` of the runs `made..` and the passes of their blurs, which
    /// they share, and answers the stage of these.
    fn blurred_runs(&mut self, made: usize, count: usize) -> StageId {
        let mut layout = self.frame.sheet_layouts.pop().unwrap_or_default();
        for run in &self.frame.backdrops[made..made + count] {
            let plan = lone_blur(&run.chain, &run.draw, self.frame.max_extent);
            let plan = plan.expect("BUG: a run that shares its passes is one blur");
            layout.holds.push(plan.result().map());
            let plan = TilePlan::Blur(plan);
            layout.tiles.push(FilterTile {
                input: layout.inputs.len() as u32,
                input_at: [0; 2],
                places: plan.places(),
                plan,
            });
            layout.inputs.push(run.copy);
        }
        let stage = self.sheet_passes(&mut layout);
        layout.reads.clear();
        let runs = &mut self.frame.backdrops[made..made + count];
        for (run, (step, holds)) in runs.iter_mut().zip(layout.made.drain(..)) {
            run.blurred = Some(step);
            run.holds = Some(holds);
        }
        self.frame.sheet_layouts.push(layout);
        stage
    }

    /// Declares the copy of what `draw` reads of `attachment` and the targets
    /// of the steps of `chain` over it, but for a run that `shares` its passes ([`Self::blurred_runs`]).
    fn run(
        &mut self,
        chain: &[ImageFilterPass],
        draw: backdrop::Draw,
        attachment: TextureHandle,
        shares: bool,
    ) {
        let texture = self.transient("Backdrop Copy", draw.copy.dim, self.format());
        let pass = self
            .frame
            .graph
            .add_pass("Backdrop Copy", PassKind::Copy, |pass| {
                pass.read(attachment).write_color(texture, None);
            });
        let first = self.frame.steps.len() as u32;
        let mut current = texture;
        let max_extent = self.frame.max_extent;
        let steps = if shares { &[] } else { chain };
        for size in steps
            .iter()
            .zip(&draw.steps)
            .flat_map(|(pass, step)| pass_target_sizes(pass, step, max_extent))
        {
            current = self.filter_step("Backdrop Effect", current, size).texture;
        }
        self.frame.backdrops.push(BackdropRun {
            chain: chain.iter().cloned().collect(),
            draw,
            copy: Step { pass, texture },
            effect: first..self.frame.steps.len() as u32,
            holds: None,
            blurred: None,
        });
    }

    /// A live 2D surface of a 3D scene draws at the root origin into a
    /// texture of its own size.
    fn surface(&mut self, surface: &mut IsolatedSurface) {
        let attachment = self.frame.graph.import_texture("Live Surface", true);
        self.items(
            &mut surface.items,
            Some(&mut surface.final_segment),
            LowerContext {
                origin: AttachmentOrigin::ROOT,
                size: (surface.width.max(1), surface.height.max(1)),
                attachment,
                backing: Some((surface.width.max(1), surface.height.max(1))),
            },
        );
    }

    /// A layer draws its items into a content transient cut to its bounds,
    /// runs the filters its quad does not apply, eight to a pass, and composites the last
    /// texture into the attachment of `context`. A layer whose bounds miss
    /// the attachment declares nothing: replay skips it before it reads a
    /// stage.
    fn layer(&mut self, layer: &mut PendingOpacityLayer, context: LowerContext) {
        let Some((origin, size)) =
            tight_attachment_bounds(layer.target(), context.origin, context.size)
        else {
            layer.stage = None;
            return;
        };
        let content = self.content_step("Layer Content", size);
        self.items(
            &mut layer.items,
            Some(&mut layer.final_segment),
            LowerContext {
                origin,
                size,
                attachment: content.texture,
                backing: Some(size),
            },
        );
        let stage = self.layer_chain(content, &layer.filters, size, context.attachment);
        layer.stage = Some(stage);
        if !layer.shown_as.is_empty() {
            let (content, filters) = self.frame.layer(layer.stage);
            let last = filters.last().copied().unwrap_or(content);
            let holds = Texels::of(FilterFrame { origin, dim: size }).map();
            for &shown in &layer.shown_as {
                self.show(shown, last, holds);
            }
        }
    }

    /// Declares one step per chunk of [`crate::filters::color_chain::MAX_FUSED_COLOR_FILTERS`]
    /// entries of `filters` over `content`, and the composite of the
    /// last texture into `attachment`.
    pub(crate) fn layer_chain(
        &mut self,
        content: Step,
        filters: &LayerFilterChain,
        size: (u32, u32),
        attachment: TextureHandle,
    ) -> StageId {
        let first = self.frame.steps.len() as u32;
        let mut current = content.texture;
        for _ in 0..fused_pass_count(filters.len()) {
            current = self.filter_step("Layer Color Chain", current, size).texture;
        }
        self.frame
            .graph
            .add_pass("Layer Composite", PassKind::Composite, |pass| {
                pass.read(current).write_color(attachment, None);
            });
        self.push_plan(StagePlan::Layer {
            content,
            filters: first..self.frame.steps.len() as u32,
        })
    }

    /// An advanced shape draws its geometry into a foreground transient cut
    /// to its bounds, which the blend composite reads against the attachment
    /// of `context`.
    fn advanced_shape(&mut self, op: &mut AdvancedShapeOp, context: LowerContext) {
        let Some((_, size)) =
            tight_attachment_bounds(op.device_bounds, context.origin, context.size)
        else {
            op.stage = None;
            return;
        };
        let content = self.content_step("Advanced Shape Foreground", size);
        self.frame
            .graph
            .add_pass("Advanced Blend Composite", PassKind::Composite, |pass| {
                pass.read(content.texture)
                    .write_color(context.attachment, None);
            });
        op.stage = Some(self.push_plan(StagePlan::Foreground { content }));
    }

    /// Declares a transient of `size` in the frame format and the 2D pass
    /// that clears it and draws content into it.
    fn content_step(&mut self, label: &'static str, size: (u32, u32)) -> Step {
        let format = self.format();
        let texture = self.transient(label, size, format);
        let pass = self
            .frame
            .graph
            .add_pass(label, PassKind::Render2d, |pass| {
                pass.write_color(texture, Some(wgpu::Color::TRANSPARENT));
            });
        Step { pass, texture }
    }

    fn filter(&mut self, op: &mut FilterOp, context: LowerContext) {
        // Admission refuses a filter whose frame is empty or past the
        // device's texture limit before replay reads its stages; declaring
        // its textures would acquire them first.
        let max_extent = self.frame.max_extent;
        let fits = |(width, height): (u32, u32)| {
            width != 0 && height != 0 && width.max(height) <= max_extent
        };
        if !fits(op.fb_dim) || !op.pass_frames.iter().all(|frame| fits(frame.dim)) {
            return;
        }
        // One whose support leaves the finite range is refused there too.
        let Ok(steps) = op.steps() else {
            return;
        };
        let input = self.filter_input(op.fb_dim);
        self.items(
            &mut op.items,
            Some(&mut op.input),
            LowerContext {
                origin: op.fb_origin,
                size: op.fb_dim,
                attachment: input.texture,
                backing: Some(op.fb_dim),
            },
        );
        let stage = self.filter_chain(input, &op.passes, &steps, context.attachment);
        op.stage = Some(stage);
        if let Some(content) = op.shown_as {
            let (input, steps) = self.frame.filter(op.stage);
            let last = (0..op.passes.len())
                .rev()
                .find_map(|at| steps.pass(at).last());
            let last = last.copied().unwrap_or(input);
            self.show(content, last, op.makes().map());
        }
    }

    /// Declares the passes of the filters that share those of the one at `first` of `items`: what each
    /// reads, the passes of all, each into a texture that holds a tile of every one, and what
    /// shows them.
    fn filter_sheet(&mut self, items: &mut [DrawItem], first: usize, context: LowerContext) {
        let DrawItem::Filter(op) = &items[first] else {
            panic!("BUG: a sheet begins at a filter");
        };
        let Some(SharedPasses { sheet, members, .. }) = op.shared else {
            panic!("BUG: a filter that shares passes says with which");
        };
        let mut layout = self.frame.sheet_layouts.pop().unwrap_or_default();
        let max_extent = self.frame.max_extent;
        for op in filters_of(&mut items[first..], sheet, members) {
            let content = op
                .shown_as
                .expect("BUG: a segment shows a filter of a sheet");
            let shared = op.shared.as_ref();
            let (holder, frame) = match shared.map(|shared| &shared.input) {
                Some(SheetInput::Of(holder)) => (*holder, None),
                Some(SheetInput::Holds { frame, .. }) => (content, Some(*frame)),
                None => panic!("BUG: a filter of a sheet has an input"),
            };
            if let Some(frame) = frame {
                let input = self.filter_input(frame.dim);
                self.items(
                    &mut op.items,
                    Some(&mut op.input),
                    LowerContext {
                        origin: frame.origin,
                        size: frame.dim,
                        attachment: input.texture,
                        backing: Some(frame.dim),
                    },
                );
                layout.inputs.push(input);
                layout.holders.push((holder, frame.origin));
            }
            // Replay refuses the frame where one has no plan.
            let Some(plan) = op.tile_plan(max_extent) else {
                continue;
            };
            let input = (layout.holders.iter())
                .rposition(|(of, ..)| *of == holder)
                .expect("BUG: an input stands before the filters that draw in it");
            let origin = layout.holders[input].1;
            let from = |start: i64, origin: i64| {
                u32::try_from(start - origin).expect("BUG: a frame lies in the input that holds it")
            };
            layout.tiles.push(FilterTile {
                input: input as u32,
                input_at: [
                    from(op.fb_origin.x, origin.x),
                    from(op.fb_origin.y, origin.y),
                ],
                places: plan.places(),
                plan,
            });
            layout.contents.push(content);
            layout.holds.push(op.makes().map());
        }
        let stage = self.sheet_passes(&mut layout);
        layout.holders.clear();
        for (content, (step, holds)) in layout.contents.drain(..).zip(layout.made.drain(..)) {
            self.show(content, step, holds);
        }
        self.read_together(&layout.reads, context.attachment);
        self.frame.sheet_layouts.push(layout);
        if let DrawItem::Filter(op) = &mut items[first] {
            op.stage = Some(stage);
        }
    }

    /// Lays out what each pass of the filters of `layout` writes and declares the passes. Leaves the texture
    /// each filter ends in, with the texels it holds there, in `made`, and those textures in `reads`.
    fn sheet_passes(&mut self, layout: &mut SheetLayout) -> StageId {
        let max_extent = self.frame.max_extent;
        let made = self.frame.filter_tiles.len();
        self.frame.filter_tiles.append(&mut layout.tiles);
        let first_input = self.frame.sheet_inputs.len();
        self.frame.sheet_inputs.append(&mut layout.inputs);
        let first = self.frame.pass_sheets.len();
        let passes = (self.frame.filter_tiles[made..].iter())
            .map(|tile| tile.places.len())
            .max();
        // Where the textures of each pass begin.
        let mut begun = SmallVec::<[usize; MAX_PASSES]>::new();
        for pass in 0..passes.unwrap_or(0) {
            let tiles = &self.frame.filter_tiles[made..];
            layout.places.clear();
            layout
                .places
                .extend(tiles.iter().filter_map(|tile| tile.places.get(pass)));
            sheet_layout::lay_out(
                &mut layout.places,
                max_extent,
                &mut layout.order,
                &mut layout.sizes,
            );
            begun.push(self.frame.pass_sheets.len());
            for (sheet, size) in (0_u32..).zip(layout.sizes.drain(..)) {
                layout.reads.clear();
                let tiles = self.frame.filter_tiles[made..].iter();
                let tiles = tiles.filter(|tile| pass < tile.places.len());
                for (tile, place) in tiles.zip(&layout.places) {
                    if place.sheet != sheet {
                        continue;
                    }
                    let source = match pass.checked_sub(1) {
                        None => self.frame.sheet_inputs[first_input + tile.input as usize],
                        Some(earlier) => {
                            let written = tile.places[earlier].sheet;
                            self.frame.pass_sheets[begun[earlier] + written as usize].step
                        }
                    };
                    if !layout.reads.contains(&source.texture) {
                        layout.reads.push(source.texture);
                    }
                }
                let format = self.format();
                let texture = self.transient("Filter Sheet", size, format);
                let reads = &layout.reads;
                let id = self
                    .frame
                    .graph
                    .add_pass("Filter Sheet", PassKind::Filter, |pass| {
                        for &texture in reads {
                            pass.read(texture);
                        }
                        pass.write_color(texture, Some(wgpu::Color::TRANSPARENT));
                    });
                self.frame.pass_sheets.push(PassSheet {
                    step: Step { pass: id, texture },
                    pass: pass as u32,
                    size,
                });
            }
            let places = (self.frame.filter_tiles[made..].iter_mut())
                .filter_map(|tile| tile.places.get_mut(pass));
            for (written, place) in places.zip(&layout.places) {
                *written = *place;
            }
        }
        layout.reads.clear();
        for (at, holds) in layout.holds.drain(..).enumerate() {
            let places = &self.frame.filter_tiles[made + at].places;
            let place = *places.last().expect("BUG: a filter has at least one pass");
            let sheet = self.frame.pass_sheets[begun[places.len() - 1] + place.sheet as usize];
            if !layout.reads.contains(&sheet.step.texture) {
                layout.reads.push(sheet.step.texture);
            }
            let holds = TexelMap {
                first: place.at,
                size: sheet.size,
                ..holds
            };
            layout.made.push((sheet.step, holds));
        }
        self.push_plan(StagePlan::Sheet {
            inputs: first_input as u32..self.frame.sheet_inputs.len() as u32,
            tiles: made as u32..self.frame.filter_tiles.len() as u32,
            sheets: first as u32..self.frame.pass_sheets.len() as u32,
        })
    }

    /// Declares a filter's input transient and the pass its content draws in.
    pub(crate) fn filter_input(&mut self, fb_dim: (u32, u32)) -> Step {
        self.content_step("Filter Input", fb_dim)
    }

    /// Declares the passes of a chain over `input`, each with what it reads
    /// and writes, and the composite of the last into `attachment`.
    pub(crate) fn filter_chain(
        &mut self,
        input: Step,
        passes: &[ImageFilterPass],
        steps: &[ChainStep],
        attachment: TextureHandle,
    ) -> StageId {
        let chain_start = self.frame.chain.len() as u32;
        let mut current = input.texture;
        for (pass, step) in passes.iter().zip(steps) {
            let first = self.frame.steps.len() as u32;
            let label = match pass {
                ImageFilterPass::Blur { .. } => "Blur",
                ImageFilterPass::Morph { .. } => "Morphology",
                ImageFilterPass::Lut(_) => "Color LUT",
                ImageFilterPass::ColorMatrix(_) => "Color Matrix",
                ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_) => "Resample",
                ImageFilterPass::Program(_) => "Fragment Program",
            };
            for size in pass_target_sizes(pass, step, self.frame.max_extent) {
                current = self.filter_step(label, current, size).texture;
            }
            self.frame.chain.push(first..self.frame.steps.len() as u32);
        }
        self.frame
            .graph
            .add_pass("Filter Composite", PassKind::Composite, |pass| {
                pass.read(current).write_color(attachment, None);
            });
        self.push_plan(StagePlan::Filter {
            input,
            chain: chain_start..self.frame.chain.len() as u32,
        })
    }

    /// Declares the passes of the shadow `items[first]` and of all that share them: those a segment
    /// shows under the number of its sheet. A shadow whose passes an earlier one draws declares
    /// nothing.
    fn path_shadow(&mut self, items: &mut [DrawItem], first: usize, context: LowerContext) {
        let shadow_of = |item: &'_ DrawItem| match item {
            DrawItem::PathShadow(op) => op.shown_as,
            _ => None,
        };
        let sheet = shadow_of(&items[first]);
        if sheet.is_some_and(|shown| shown.content != shown.sheet) {
            return;
        }
        let op_of = |at: usize| match &items[at] {
            DrawItem::PathShadow(op) => op,
            _ => panic!("BUG: a tile is of a path shadow"),
        };
        let mut layout = std::mem::take(&mut self.frame.shadow_layout);
        let made = self.frame.shadow_tiles.len();
        let last = if sheet.is_some() {
            items.len()
        } else {
            first + 1
        };
        let max_extent = self.frame.max_extent;
        for (at, item) in items.iter().enumerate().take(last).skip(first) {
            let DrawItem::PathShadow(op) = item else {
                continue;
            };
            match (sheet, op.shown_as) {
                (Some(_), None) => continue,
                // Sheets come one after another: what is of the next ends this one.
                (Some(of), Some(shown)) if of.sheet != shown.sheet => break,
                _ => {}
            }
            let tile = ShadowTile::visible_tile(op, context.origin, context.size, max_extent);
            let Some(tile) = tile else {
                continue;
            };
            let tiles = &mut self.frame.shadow_tiles;
            let cast_by = |tile: &SheetTile| op_of(first + tile.item as usize);
            let twin = shadow_sheet::twin(&tiles[made..], (op, &tile), cast_by);
            let place = twin.unwrap_or(tiles.len() - made);
            if twin.is_none() {
                tiles.push(SheetTile::new(tile, (at - first) as u32));
            }
            if let Some(shown) = op.shown_as {
                layout.shown.push((shown.content, tile, place));
            }
        }
        let stage = self.shadow_sheets(made, &mut layout, context);
        self.frame.shadow_layout = layout;
        if let DrawItem::PathShadow(op) = &mut items[first] {
            op.stage = Some(stage);
        }
    }

    /// Lays out the shadow tiles from `made` on, declares the passes of their sheets, and names the
    /// textures of the contents of `layout`.
    fn shadow_sheets(
        &mut self,
        made: usize,
        layout: &mut ShadowLayout,
        context: LowerContext,
    ) -> StageId {
        let max_extent = self.frame.max_extent;
        let tiles = &mut self.frame.shadow_tiles[made..];
        sheet_layout::lay_out(tiles, max_extent, &mut layout.order, &mut layout.sizes);
        let first = self.frame.shadow_sheets.len();
        for size in layout.sizes.drain(..) {
            let sheet = self.shadow_sheet(size, context.attachment);
            self.frame.shadow_sheets.push(sheet);
        }
        for (content, tile, place) in layout.shown.drain(..) {
            let shown = self.frame.shadow_tiles[made + place];
            let sheet = self.frame.shadow_sheets[first + shown.sheet as usize];
            self.show(content, sheet.steps[2], shown.shown_as(&tile, sheet.size));
        }
        self.push_plan(StagePlan::PathShadows {
            attachment: (context.origin, context.size),
            tiles: made as u32..self.frame.shadow_tiles.len() as u32,
            sheets: first as u32..self.frame.shadow_sheets.len() as u32,
        })
    }

    /// Declares the plan of one shadow with `tile`, composited into `attachment` of the origin and size
    /// `cut_by`.
    #[cfg(feature = "testing")]
    pub(crate) fn lone_shadow(
        &mut self,
        tile: ShadowTile,
        (origin, size): (AttachmentOrigin, (u32, u32)),
        attachment: TextureHandle,
    ) -> StageId {
        let mut layout = std::mem::take(&mut self.frame.shadow_layout);
        let made = self.frame.shadow_tiles.len();
        self.frame.shadow_tiles.push(SheetTile::new(tile, 0));
        let context = LowerContext {
            origin,
            size,
            attachment,
            backing: None,
        };
        let stage = self.shadow_sheets(made, &mut layout, context);
        self.frame.shadow_layout = layout;
        stage
    }

    /// Declares the mask of a sheet of path shadows, its two blur passes and the composite into
    /// `attachment`.
    fn shadow_sheet(&mut self, size: (u32, u32), attachment: TextureHandle) -> ShadowSheet {
        let format = self.format();
        let mut step = |label, kind, format, reads: &[Step]| {
            let texture = self.transient(label, size, format);
            let pass = self.frame.graph.add_pass(label, kind, |pass| {
                for step in reads {
                    pass.read(step.texture);
                }
                pass.write_color(texture, Some(wgpu::Color::TRANSPARENT));
            });
            Step { pass, texture }
        };
        let mask = step(
            "Path Shadow Mask Pass",
            PassKind::Render2d,
            COVERAGE_FORMAT,
            &[],
        );
        let blurred = step(
            "Path Shadow First Blur Pass",
            PassKind::Filter,
            COVERAGE_FORMAT,
            &[mask],
        );
        let shadow = step(
            "Path Shadow Second Blur Pass",
            PassKind::Filter,
            format,
            &[blurred, mask],
        );
        self.frame
            .graph
            .add_pass("Path Shadow Composite", PassKind::Composite, |pass| {
                pass.read(shadow.texture).write_color(attachment, None);
            });
        ShadowSheet {
            size,
            steps: [mask, blurred, shadow],
        }
    }

    /// Names the texture `step` writes as that of `content`.
    fn show(&mut self, ShownContent(content): ShownContent, step: Step, holds: TexelMap) {
        let contents = &mut self.frame.shown_contents;
        let content = content as usize;
        contents.resize(contents.len().max(content + 1), None);
        contents[content] = Some(ContentTexture { step, holds });
    }

    /// Imports an attachment the frame graph does not own.
    #[cfg(feature = "testing")]
    pub(crate) fn import_attachment(&mut self, label: &'static str) -> TextureHandle {
        self.frame.graph.import_texture(label, true)
    }

    fn push_plan(&mut self, plan: StagePlan) -> StageId {
        let id = StageId(self.frame.plans.len() as u32);
        self.frame.plans.push(plan);
        id
    }
}

/// The backdrop read among `items` at `at`, `None` where another item is.
fn backdrop_op(items: &[DrawItem], at: usize) -> Option<&BackdropOp> {
    match &items[at] {
        DrawItem::Backdrop(op) => Some(op),
        _ => None,
    }
}

/// The blur of a run of a backdrop, where that is all its `chain` does and it reads the attachment.
fn lone_blur(
    chain: &[ImageFilterPass],
    draw: &backdrop::Draw,
    max_extent: u32,
) -> Option<BlurPlan> {
    let ([blur], [step], Some(_)) = (chain, draw.steps.as_slice(), draw.read) else {
        return None;
    };
    BlurPlan::of(blur, step, max_extent)
}

/// The size of each texture `pass` writes over `step`, in order: a blur's
/// passes and a morphology's, a colour step's one, a resample's one over
/// the frame it writes, none for an identity. The lowering declares these
/// and replay binds them in the same order; the match has no `_` arm, so a
/// new pass kind declares its targets here.
pub(crate) fn pass_target_sizes(
    pass: &ImageFilterPass,
    step: &ChainStep,
    max_extent: u32,
) -> SmallVec<[(u32, u32); MAX_PASSES]> {
    match pass {
        ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            correlation,
            tile_mode,
        } => BlurPlan::new(
            blur_kernel([*sigma_x, *sigma_y], *correlation),
            *tile_mode,
            step,
            max_extent,
        )
        .passes()
        .iter()
        .map(|pass| pass.target.size())
        .collect(),
        ImageFilterPass::Morph { radius, .. } => MorphPlan::new(*radius)
            .passes()
            .iter()
            .map(|_| step.input.dim)
            .collect(),
        ImageFilterPass::Lut(_) | ImageFilterPass::ColorMatrix(_) | ImageFilterPass::Program(_) => {
            smallvec![step.input.dim]
        }
        ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_) => {
            smallvec![step.output.dim]
        }
    }
}

/// What a filter chain's steps ask of a frame: the one model a layer
/// filter's admission and a backdrop's charge. Their targets are loans of the
/// layer pool, which the memory ledger counts, so the model holds no bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChainCost {
    /// Texture fetches.
    pub(crate) work: usize,
    /// Render passes.
    pub(crate) subpasses: usize,
}

/// The cost of `steps`, each a pass with what it reads and writes, on a
/// device whose textures are at most `max_extent` texels a side. The match
/// has no `_` arm: a new pass kind fails to compile until it has a cost.
pub(crate) fn chain_cost<'a>(
    steps: impl IntoIterator<Item = (&'a ImageFilterPass, &'a ChainStep)>,
    max_extent: u32,
) -> crate::error::Result<ChainCost> {
    let overflow = || crate::error::Error::PreparedResourceOverflow;
    let area = |(width, height): (u32, u32)| {
        (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(overflow)
    };
    let mut total = ChainCost::default();
    for (pass, step) in steps {
        let read = area(step.input.dim)?;
        let written = area(step.output.dim)?;
        // Refuses a length no shader arithmetic holds.
        pass.support_radius()?;
        let (work, subpasses) = match pass {
            ImageFilterPass::Blur {
                sigma_x,
                sigma_y,
                correlation,
                tile_mode,
            } => {
                let plan = BlurPlan::new(
                    blur_kernel([*sigma_x, *sigma_y], *correlation),
                    *tile_mode,
                    step,
                    max_extent,
                );
                (plan.fetches().ok_or_else(overflow)?, plan.passes().len())
            }
            ImageFilterPass::Morph { radius, .. } => {
                let plan = MorphPlan::new(*radius);
                (
                    read.checked_mul(plan.samples()).ok_or_else(overflow)?,
                    plan.passes().len(),
                )
            }
            ImageFilterPass::ColorMatrix(_)
            | ImageFilterPass::Lut(_)
            | ImageFilterPass::Program(_) => (read, 1),
            ImageFilterPass::Resample { filter, .. } => {
                (filter.fetches(written).ok_or_else(overflow)?, 1)
            }
            ImageFilterPass::Projective(projective) => (
                projective
                    .filter
                    .fetches(projective.samples(step.output))
                    .ok_or_else(overflow)?,
                1,
            ),
        };
        total = ChainCost {
            work: total.work.checked_add(work).ok_or_else(overflow)?,
            subpasses: total
                .subpasses
                .checked_add(subpasses)
                .ok_or_else(overflow)?,
        };
    }
    Ok(total)
}

/// Bytes of the transient textures a compiled graph declares, each in its own
/// allocation, and of the physical slots its aliasing binds them to:
/// `(declared, aliased)`.
#[cfg(all(test, feature = "testing"))]
#[must_use]
pub(crate) fn transient_bytes(graph: &RenderGraph) -> (u64, u64) {
    use super::node::TextureBacking;
    let (textures, schedule) = graph.textures_and_schedule();
    let bytes = |desc: &TransientTextureDesc| {
        let texel = u64::from(desc.format.block_copy_size(None).unwrap_or(4));
        u64::from(desc.width) * u64::from(desc.height) * texel
    };
    let mut declared = 0;
    let mut slots: SmallVec<[(usize, u64); 16]> = SmallVec::new();
    for interval in &schedule.transients {
        let TextureBacking::Transient(desc) = textures[interval.texture.0 as usize].kind else {
            continue;
        };
        declared += bytes(&desc);
        if !slots
            .iter()
            .any(|(slot, _)| *slot == interval.physical_slot)
        {
            slots.push((interval.physical_slot, bytes(&desc)));
        }
    }
    (declared, slots.iter().map(|(_, bytes)| bytes).sum())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    /// A failed `finish` after a scheduled frame must leave no stale
    /// `pass_slots` behind from the earlier frame.
    ///
    /// Red-check: remove `self.pass_slots.clear()` from `FrameGraph::begin`,
    /// and `frame.is_scheduled(scheduled_step)` reads frame 1's slot `0` and
    /// returns `true`.
    /// ```diff
    /// src/graph/frame.rs
    ///         self.plans.clear();
    ///         self.steps.clear();
    ///         self.chain.clear();
    /// -        self.pass_slots.clear();
    /// ```
    #[test]
    fn failed_finish_clears_previous_frames_scheduled_pass_slots() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 8);
        let mut frame = FrameGraph::default();

        let scheduled_step = {
            let mut builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192);
            let target = builder.import_attachment("target");
            let input = builder.filter_input((64, 64));
            let _ = builder.filter_chain(input, &[], &[], target);
            input
        };
        frame.finish(&mut pool).expect("frame 1 compiles");
        assert!(frame.is_scheduled(scheduled_step));

        let unwritten = {
            let builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192);
            let target = builder.frame.graph.import_texture("target", true);
            let stale = builder.frame.graph.create_transient(
                "unwritten",
                TransientTextureDesc {
                    width: 64,
                    height: 64,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                },
            );
            let pass = builder
                .frame
                .graph
                .add_pass("bad_pass", PassKind::Composite, |p| {
                    p.read(stale).write_color(target, None);
                });
            assert_eq!(pass, scheduled_step.pass);
            stale
        };
        assert_eq!(
            frame.finish(&mut pool),
            Err(CompileError::UnwrittenTransient(unwritten))
        );
        assert!(
            !frame.is_scheduled(scheduled_step),
            "unscheduled PassId(0) of a failed frame must not inherit frame 1's slot"
        );
    }
}
