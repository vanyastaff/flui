//! The frame's 2D offscreen [`RenderGraph`] (ADR-0429).
//!
//! Before replay encodes anything, [`FrameGraph::lower`] walks the recorded
//! draw order, nested layers, filter inputs and live 3D surfaces' 2D items
//! included, and declares the offscreen stages of every `DrawItem::Backdrop`
//! (its group snapshot, sampled copy and effect chain), `DrawItem::Filter`,
//! `DrawItem::PathShadow`, `DrawItem::OpacityLayer` (its content and its
//! layer filter chain) and `DrawItem::AdvancedShape` (its foreground) on one
//! graph: each stage's transients, the passes that write and read them, and
//! the composite that writes the attachment the item draws into. One compile
//! then gives every transient its interval in the frame's pass order and packs
//! them onto [`TexturePool`] slots, so the textures of one item reuse those of
//! an earlier item, and one materialize acquires the slots.
//!
//! Outside this graph: four-sample multisample attachments live in
//! [`SampleAttachments`](crate::resources::sample_attachments::SampleAttachments)
//! (ADR-0454 §3); clip masks ([`clip_mask`](crate::replay::clip_mask)),
//! isolated coverage scratch and an advanced blend's backdrop copy take
//! [`TexturePool`] textures directly; and 3D targets (`Scene3d` and
//! `CardScene3d`, plus their resolved and live-surface textures) schedule
//! through `Scene3dResources`'s own [`RenderGraph`] and attachments.
//!
//! The lowering writes a [`StageId`] into each op it lowered; replay finds the
//! op's textures and attachment operations through it and encodes the passes
//! in declaration order, the order the schedule keeps. The bindings go back to
//! the pool once the frame's replay returns, on every exit.

use std::ops::Range;

use super::{
    PassId, PassKind, RenderGraph, TextureHandle, TransientBindings, TransientTextureDesc,
    compile::CompileError,
};
use crate::{
    pixel_space::AttachmentOrigin,
    record::{
        backdrop_plan as backdrop,
        command_ir::{
            AdvancedShapeOp, BackdropOp, DrawItem, FilterFrame, FilterOp, ImageFilterPass,
            LayerFilter, LayerFilterChain, PathShadowOp, PendingOpacityLayer,
        },
        spatial::{IsolatedSurface, SpatialPayload},
        stage_geometry::{
            BlurTerminal, ShadowTile, blur_sampling_work_with_terminal,
            blur_target_sizes_with_terminal, fused_pass_count, tight_attachment_bounds,
        },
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
    #[cfg(feature = "testing")]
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

#[derive(Clone, Debug)]
enum StagePlan {
    Filter {
        input: Step,
        /// One range of `steps` per entry of the op's `passes`.
        chain: Range<u32>,
    },
    PathShadow {
        /// The attachment origin and size the tile was cut by.
        attachment: (AttachmentOrigin, (u32, u32)),
        tile: Option<ShadowTile>,
        /// Mask, blur across and blur down, when `tile` is `Some`.
        steps: Range<u32>,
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
        /// The group snapshot the read copies from, and whether this read
        /// is the one that captures it.
        snapshot: Option<(Step, bool)>,
        /// The copy and the effect's targets, when the read writes.
        steps: Option<BackdropSteps>,
    },
}

/// The copy of a backdrop read and the targets the steps of its chain write.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BackdropSteps {
    /// The copy of the rect the read samples, from the attachment or the
    /// group snapshot.
    pub(crate) copy: Step,
    /// The range of the frame's steps the effect writes, in order.
    effect: (u32, u32),
}

/// The frame's render graph, its lowering plans and its bound textures.
///
/// Every `Vec` keeps its capacity across frames, so lowering, compiling and
/// materializing a warm frame allocate nothing.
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
    /// The group snapshots captured in the attachments being lowered, keyed
    /// by group and region pass; `snapshot_scope` is where the innermost
    /// attachment's entries start, since a group never reads another
    /// attachment's snapshot.
    snapshots: Vec<(flui_layer::BackdropGroupKey, u32, Step)>,
    snapshot_scope: usize,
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
        let mut builder = self.begin(format, max_extent, pool);
        let attachment = builder.frame.graph.import_texture("Frame Attachment", true);
        builder.items(
            items,
            LowerContext {
                origin: root.origin,
                size: root.size,
                attachment,
                backing: root.backing,
            },
        );
        self.finish(pool)
    }

    /// Clears the previous frame's graph and plans and returns the builder
    /// that declares this frame's stages.
    pub(crate) fn begin(
        &mut self,
        format: wgpu::TextureFormat,
        max_extent: u32,
        pool: &mut TexturePool,
    ) -> FrameGraphBuilder<'_> {
        self.bindings.release(pool);
        self.graph.reset();
        self.plans.clear();
        self.steps.clear();
        self.chain.clear();
        self.pass_slots.clear();
        self.snapshots.clear();
        self.snapshot_scope = 0;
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

    /// Returns every bound texture to `pool`.
    pub(crate) fn release(&mut self, pool: &mut TexturePool) {
        self.bindings.release(pool);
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

    /// The tile of the path shadow lowered as `stage` and its mask, blur
    /// across and blur down steps; `None` when no pixel of it shows.
    ///
    /// Replay passes the attachment it draws into: the lowering cut the tile
    /// by the one it tracked, and the two are the same attachment.
    pub(crate) fn path_shadow(
        &self,
        stage: Option<StageId>,
        attachment: (AttachmentOrigin, (u32, u32)),
    ) -> Option<(ShadowTile, [Step; 3])> {
        let StagePlan::PathShadow {
            attachment: lowered,
            tile,
            steps,
        } = self.plan(stage)
        else {
            panic!("BUG: a path shadow op's stage is a path shadow plan");
        };
        assert_eq!(
            *lowered, attachment,
            "BUG: the frame lowering tracks the attachment replay draws a path shadow into"
        );
        let tile = (*tile)?;
        let steps = &self.steps[steps.start as usize..steps.end as usize];
        Some((tile, [steps[0], steps[1], steps[2]]))
    }

    /// The content step of the layer lowered as `stage` and the steps of its
    /// filter chain, one per filter in the layer's order.
    pub(crate) fn layer(&self, stage: Option<StageId>) -> (Step, &[Step]) {
        let StagePlan::Layer { content, filters } = self.plan(stage) else {
            panic!("BUG: an opacity layer's stage is a layer plan");
        };
        (
            *content,
            &self.steps[filters.start as usize..filters.end as usize],
        )
    }

    /// The group snapshot of the backdrop read lowered as `stage`, with
    /// whether this read captures it, and its copy and effect steps when it
    /// writes.
    pub(crate) fn backdrop(
        &self,
        stage: Option<StageId>,
    ) -> (Option<(Step, bool)>, Option<BackdropSteps>) {
        let StagePlan::Backdrop { snapshot, steps } = self.plan(stage) else {
            panic!("BUG: a backdrop op's stage is a backdrop plan");
        };
        (*snapshot, *steps)
    }

    /// The steps the effect of a backdrop read writes, in order.
    pub(crate) fn backdrop_effect(&self, steps: BackdropSteps) -> &[Step] {
        &self.steps[steps.effect.0 as usize..steps.effect.1 as usize]
    }

    /// Whether `step`'s pass survived culling: a group snapshot no later
    /// read copies from is never scheduled or bound.
    pub(crate) fn is_scheduled(&self, step: Step) -> bool {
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
                sample_count: 1,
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

    /// Lowers the items that draw into the attachment of `context`, whose
    /// group snapshots no other attachment reads.
    fn items(&mut self, items: &mut [DrawItem], context: LowerContext) {
        let outer_scope =
            std::mem::replace(&mut self.frame.snapshot_scope, self.frame.snapshots.len());
        for item in items {
            match item {
                DrawItem::Backdrop(op) => self.backdrop(op, context),
                DrawItem::Filter(op) => self.filter(op, context),
                DrawItem::PathShadow(op) => self.path_shadow(op, context),
                DrawItem::OpacityLayer(layer) => self.layer(layer, context),
                DrawItem::AdvancedShape(op) => self.advanced_shape(op, context),
                DrawItem::Spatial(op) => {
                    let surfaces = match &mut op.payload {
                        SpatialPayload::Scene3d { live_surfaces, .. } => live_surfaces,
                        SpatialPayload::CardScene3d { card_surfaces, .. } => card_surfaces,
                    };
                    for surface in surfaces.iter_mut().flatten() {
                        self.surface(surface);
                    }
                }
                DrawItem::Segment(_) | DrawItem::ShaderFill(_) => {}
            }
        }
        self.frame.snapshots.truncate(self.frame.snapshot_scope);
        self.frame.snapshot_scope = outer_scope;
    }

    /// A backdrop read copies the rect it samples from its attachment, or
    /// from its group's snapshot of it, into one transient, runs each step of
    /// its chain into the targets its plan sizes and composites the last into
    /// the attachment. The first read of a group in an attachment captures
    /// the snapshot by a copy pass the later reads depend on. A read that
    /// replay refuses or skips before its capture point declares nothing.
    fn backdrop(&mut self, op: &mut BackdropOp, context: LowerContext) {
        op.stage = None;
        let Ok(backdrop::Plan::Planned(geometry)) = backdrop::Geometry::plan(
            op,
            context.origin,
            context.size,
            context.backing,
            self.frame.max_extent,
        ) else {
            return;
        };
        let format = self.format();
        let snapshot = op.group.as_ref().map(|group| {
            let scope = &self.frame.snapshots[self.frame.snapshot_scope..];
            if let Some((_, _, step)) = scope
                .iter()
                .find(|(key, pass, _)| key == group && *pass == op.region_pass)
            {
                return (*step, false);
            }
            let texture = self.transient("Backdrop Snapshot", geometry.snapshot_extent, format);
            let pass = self
                .frame
                .graph
                .add_pass("Backdrop Snapshot", PassKind::Copy, |pass| {
                    pass.read(context.attachment).write_color(texture, None);
                });
            let step = Step { pass, texture };
            self.frame
                .snapshots
                .push((group.clone(), op.region_pass, step));
            (step, true)
        });
        let steps = geometry.draw.map(|draw| {
            let source = snapshot.map_or(context.attachment, |(step, _)| step.texture);
            let texture = self.transient("Backdrop Copy", draw.copy.dim, format);
            let pass = self
                .frame
                .graph
                .add_pass("Backdrop Copy", PassKind::Copy, |pass| {
                    pass.read(source).write_color(texture, None);
                });
            let first = self.frame.steps.len() as u32;
            let mut current = texture;
            for size in op.chain.iter().zip(&draw.steps).flat_map(|(pass, step)| {
                pass_target_sizes(pass, step.input.dim, step.output.dim, step.terminal)
            }) {
                current = self.filter_step("Backdrop Effect", current, size).texture;
            }
            self.frame
                .graph
                .add_pass("Backdrop Composite", PassKind::Composite, |pass| {
                    pass.read(current).write_color(context.attachment, None);
                });
            BackdropSteps {
                copy: Step { pass, texture },
                effect: (first, self.frame.steps.len() as u32),
            }
        });
        op.stage = Some(self.push_plan(StagePlan::Backdrop { snapshot, steps }));
    }

    /// A live 2D surface of a 3D scene draws at the root origin into a
    /// texture of its own size.
    fn surface(&mut self, surface: &mut IsolatedSurface) {
        let attachment = self.frame.graph.import_texture("Live Surface", true);
        self.items(
            &mut surface.items,
            LowerContext {
                origin: AttachmentOrigin::ROOT,
                size: (surface.width.max(1), surface.height.max(1)),
                attachment,
                backing: Some((surface.width.max(1), surface.height.max(1))),
            },
        );
    }

    /// A layer draws its items into a content transient cut to its bounds,
    /// runs one filter pass per entry of its chain and composites the last
    /// texture into the attachment of `context`. A layer whose bounds miss
    /// the attachment declares nothing: replay skips it before it reads a
    /// stage.
    fn layer(&mut self, layer: &mut PendingOpacityLayer, context: LowerContext) {
        let Some((origin, size)) =
            tight_attachment_bounds(layer.bounds, context.origin, context.size)
        else {
            layer.stage = None;
            return;
        };
        let content = self.content_step("Layer Content", size);
        self.items(
            &mut layer.items,
            LowerContext {
                origin,
                size,
                attachment: content.texture,
                backing: Some(size),
            },
        );
        layer.stage = Some(self.layer_chain(content, &layer.filters, size, context.attachment));
    }

    /// Declares one filter step for a single entry of `filters`, or one fused
    /// step per chunk of [`crate::filters::color_chain::MAX_FUSED_COLOR_FILTERS`]
    /// entries for multi-stage chains, over `content` and the composite of the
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
        if filters.len() == 1 {
            let label = match filters[0] {
                LayerFilter::ColorMatrix(_) => "Layer Color Matrix",
                LayerFilter::Mode { .. } => "Layer Mode Filter",
                LayerFilter::Gamma(_) => "Layer Gamma",
            };
            current = self.filter_step(label, current, size).texture;
        } else if filters.len() > 1 {
            let passes = fused_pass_count(filters.len());
            for _ in 0..passes {
                current = self.filter_step("Layer Color Chain", current, size).texture;
            }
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
        let input = self.filter_input(op.fb_dim);
        self.items(
            &mut op.items,
            LowerContext {
                origin: op.fb_origin,
                size: op.fb_dim,
                attachment: input.texture,
                backing: Some(op.fb_dim),
            },
        );
        op.stage = Some(self.filter_chain(
            input,
            &op.passes,
            &op.pass_frames,
            op.fb_dim,
            context.attachment,
        ));
    }

    /// Declares a filter's input transient and the pass its content draws in.
    pub(crate) fn filter_input(&mut self, fb_dim: (u32, u32)) -> Step {
        self.content_step("Filter Input", fb_dim)
    }

    /// Declares the steps of `passes` over `input` and the composite of the
    /// last into `attachment`.
    pub(crate) fn filter_chain(
        &mut self,
        input: Step,
        passes: &[ImageFilterPass],
        pass_frames: &[crate::record::command_ir::FilterFrame],
        fb_dim: (u32, u32),
        attachment: TextureHandle,
    ) -> StageId {
        let chain_start = self.frame.chain.len() as u32;
        let mut current = input.texture;
        let mut dim = fb_dim;
        for (index, pass) in passes.iter().enumerate() {
            let first = self.frame.steps.len() as u32;
            let next_dim = pass_frames.get(index).map_or(dim, |frame| frame.dim);
            let label = match pass {
                ImageFilterPass::Identity => "Identity",
                ImageFilterPass::Blur { .. } => "Blur",
                ImageFilterPass::Morph { .. } => "Morphology",
                ImageFilterPass::Lut(_) => "Color LUT",
                ImageFilterPass::ColorMatrix(_) => "Color Matrix",
                ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_) => "Resample",
                ImageFilterPass::Program(_) => "Fragment Program",
            };
            for size in pass_target_sizes(pass, dim, next_dim, BlurTerminal::FullRes) {
                current = self.filter_step(label, current, size).texture;
            }
            self.frame.chain.push(first..self.frame.steps.len() as u32);
            dim = next_dim;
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

    fn path_shadow(&mut self, op: &mut PathShadowOp, context: LowerContext) {
        let tile =
            ShadowTile::visible_tile(op, context.origin, context.size, self.frame.max_extent);
        op.stage = Some(self.shadow_tile(tile, (context.origin, context.size), context.attachment));
    }

    /// Declares a path shadow's mask, its two blur passes into the tile and
    /// the tinted composite into `attachment`.
    pub(crate) fn shadow_tile(
        &mut self,
        tile: Option<ShadowTile>,
        cut_by: (AttachmentOrigin, (u32, u32)),
        attachment: TextureHandle,
    ) -> StageId {
        let first = self.frame.steps.len() as u32;
        if let Some(tile) = tile {
            let mask = self.transient("Path Shadow Mask", tile.extent, COVERAGE_FORMAT);
            let mask_pass =
                self.frame
                    .graph
                    .add_pass("Path Shadow Mask Pass", PassKind::Render2d, |pass| {
                        pass.write_color(mask, Some(wgpu::Color::TRANSPARENT));
                    });
            self.frame.steps.push(Step {
                pass: mask_pass,
                texture: mask,
            });
            let across = self.transient("Path Shadow Blur Across", tile.extent, COVERAGE_FORMAT);
            let across_pass = self.frame.graph.add_pass(
                "Path Shadow Blur Across Pass",
                PassKind::Filter,
                |pass| {
                    pass.read(mask)
                        .write_color(across, Some(wgpu::Color::TRANSPARENT));
                },
            );
            self.frame.steps.push(Step {
                pass: across_pass,
                texture: across,
            });
            let format = self.format();
            let down = self.transient("Path Shadow Blur Down Pass", tile.extent, format);
            let down_pass =
                self.frame
                    .graph
                    .add_pass("Path Shadow Blur Down Pass", PassKind::Filter, |pass| {
                        pass.read(across)
                            .read(mask)
                            .write_color(down, Some(wgpu::Color::TRANSPARENT));
                    });
            self.frame.steps.push(Step {
                pass: down_pass,
                texture: down,
            });
            self.frame
                .graph
                .add_pass("Path Shadow Composite", PassKind::Composite, |pass| {
                    pass.read(down).write_color(attachment, None);
                });
        }
        self.push_plan(StagePlan::PathShadow {
            attachment: cut_by,
            tile,
            steps: first..self.frame.steps.len() as u32,
        })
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

/// The size of each texture `pass` writes, in order, reading a frame of
/// `dim` and writing one of `next_dim` when it moves its content: the passes
/// a blur takes over `dim` and its `terminal`, a morphology's two, a colour
/// step's one, a resample's one over `next_dim`, none for an identity. The
/// lowering declares these and replay binds them in the same order; the
/// match has no `_` arm, so a new pass kind declares its targets here.
pub(crate) fn pass_target_sizes(
    pass: &ImageFilterPass,
    dim: (u32, u32),
    next_dim: (u32, u32),
    terminal: BlurTerminal,
) -> smallvec::SmallVec<[(u32, u32); 10]> {
    match pass {
        ImageFilterPass::Identity => smallvec::SmallVec::new(),
        ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            tile_mode,
        } => blur_target_sizes_with_terminal(*sigma_x, *sigma_y, *tile_mode, dim, terminal),
        ImageFilterPass::Morph { .. } => smallvec::smallvec![dim, dim],
        ImageFilterPass::Lut(_) | ImageFilterPass::ColorMatrix(_) | ImageFilterPass::Program(_) => {
            smallvec::smallvec![dim]
        }
        ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_) => {
            smallvec::smallvec![next_dim]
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

/// The cost of `steps`, each a pass with the frame it reads, the frame it
/// writes and the resolution a blur's last pass writes. The match has no `_`
/// arm: a new pass kind fails to compile until it has a cost.
pub(crate) fn chain_cost<'a>(
    steps: impl IntoIterator<Item = (&'a ImageFilterPass, FilterFrame, FilterFrame, BlurTerminal)>,
) -> crate::error::Result<ChainCost> {
    let overflow = || crate::error::Error::PreparedResourceOverflow;
    let area = |(width, height): (u32, u32)| {
        (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(overflow)
    };
    let mut total = ChainCost::default();
    for (pass, input, output, terminal) in steps {
        let read = area(input.dim)?;
        let written = area(output.dim)?;
        let (rx, ry) = pass.support_radius()?;
        let (work, subpasses) = match pass {
            ImageFilterPass::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => blur_sampling_work_with_terminal(
                *sigma_x, *sigma_y, *tile_mode, input.dim, terminal,
            )
            .ok_or_else(overflow)?,
            ImageFilterPass::Morph { .. } => {
                let taps = (rx as usize)
                    .checked_add(ry as usize)
                    .and_then(|radii| radii.checked_mul(2))
                    .and_then(|taps| taps.checked_add(2))
                    .ok_or_else(overflow)?;
                (read.checked_mul(taps).ok_or_else(overflow)?, 2)
            }
            ImageFilterPass::ColorMatrix(_)
            | ImageFilterPass::Lut(_)
            | ImageFilterPass::Program(_) => (read, 1),
            ImageFilterPass::Resample { filter, .. } => {
                (written.checked_mul(filter.taps()).ok_or_else(overflow)?, 1)
            }
            ImageFilterPass::Projective(projective) => (
                written
                    .checked_mul(projective.filter.taps())
                    .ok_or_else(overflow)?,
                1,
            ),
            ImageFilterPass::Identity => (0, 0),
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
        u64::from(desc.width) * u64::from(desc.height) * texel * u64::from(desc.sample_count)
    };
    let mut declared = 0;
    let mut slots: smallvec::SmallVec<[(usize, u64); 16]> = smallvec::SmallVec::new();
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
    #[test]
    fn failed_finish_clears_previous_frames_scheduled_pass_slots() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 8);
        let mut frame = FrameGraph::default();

        let scheduled_step = {
            let mut builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192, &mut pool);
            let target = builder.import_attachment("target");
            let input = builder.filter_input((64, 64));
            let _ = builder.filter_chain(input, &[], &[], (64, 64), target);
            input
        };
        frame.finish(&mut pool).expect("frame 1 compiles");
        assert!(frame.is_scheduled(scheduled_step));

        let unwritten = {
            let builder = frame.begin(wgpu::TextureFormat::Rgba8Unorm, 8192, &mut pool);
            let target = builder.frame.graph.import_texture("target", true);
            let stale = builder.frame.graph.create_transient(
                "unwritten",
                TransientTextureDesc {
                    width: 64,
                    height: 64,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    sample_count: 1,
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
