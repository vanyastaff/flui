//! Replay of a run of draw items onto one target.
//!
//! A frame's top-level items and an opacity layer's items are the same
//! Command IR, so they replay through one loop: a new `DrawItem` variant is
//! one arm here, and a rule of an arm (what a segment parks, which load an
//! item takes) holds for the frame and for every layer alike. Items replay in
//! the order they were recorded; that order is the compositing order.

use flui_painting::paint::BlendMode;

use crate::{
    error::Result,
    frame::RenderTarget,
    record::{
        batches::SegmentPool,
        command_ir::{DrawItem, DrawSegment},
    },
    replay::{GpuReplay, ReplayContext},
    scene3d::ScenesAhead,
};

/// Where a run of draw items replays and what it owns besides its items.
pub(crate) struct ItemRun<'t, 'p> {
    /// The attachment every item of the run draws into.
    pub(crate) target: RenderTarget<'t>,
    /// How the run's first pass loads `target`. A clear is taken by the
    /// run's first segment, or by a pass of its own when an item that is not
    /// a segment draws first; every later pass loads.
    pub(crate) first_load: wgpu::LoadOp<wgpu::Color>,
    /// Where replayed segments and SSAA buffers go back for the next frame's
    /// recording; `None` drops them.
    pub(crate) pool: Option<&'p mut SegmentPool>,
    /// The frame's 3D scenes recorded on the encode worker, keyed by item
    /// index: only the frame's top-level run has them (ADR-0432).
    pub(crate) ahead: Option<&'p mut ScenesAhead>,
}

impl GpuReplay {
    /// Replay `items`, then `tail` when it holds draws, onto `run.target`.
    ///
    /// `items` is drained on every exit. Text is a batch of its segment, so
    /// it renders wherever the segment does, with no pass of its own.
    pub(crate) fn replay_items(
        &mut self,
        items: &mut Vec<DrawItem>,
        tail: Option<&DrawSegment>,
        ctx: &mut ReplayContext<'_>,
        mut run: ItemRun<'_, '_>,
    ) -> Result<()> {
        let tail = tail.filter(|segment| !segment.is_empty());
        if matches!(run.first_load, wgpu::LoadOp::Clear(_)) && !first_pass_is_a_segment(items, tail)
        {
            let _clear = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Item Run Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: run.target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: run.first_load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            run.first_load = wgpu::LoadOp::Load;
        }
        for (index, item) in items.drain(..).enumerate() {
            self.replay_item(index, item, ctx, &mut run)?;
        }
        if let Some(tail) = tail {
            let load = std::mem::replace(&mut run.first_load, wgpu::LoadOp::Load);
            ctx.in_debug_group(ItemGroup::Segment, |ctx| {
                self.flush_segment(
                    tail,
                    ctx.viewport_size,
                    ctx.device,
                    ctx.queue,
                    ctx.pipelines,
                    ctx.resources,
                    ctx.encoder,
                    run.target,
                    load,
                )
            })?;
        }
        Ok(())
    }

    /// Replays `item` inside the debug group of its kind ([`ItemGroup`]).
    fn replay_item(
        &mut self,
        index: usize,
        item: DrawItem,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        ctx.in_debug_group(ItemGroup::of(&item), |ctx| {
            self.replay_item_in_group(index, item, ctx, run)
        })
    }

    fn replay_item_in_group(
        &mut self,
        index: usize,
        item: DrawItem,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        let target = run.target;
        match item {
            DrawItem::Segment(segment) => {
                let load = std::mem::replace(&mut run.first_load, wgpu::LoadOp::Load);
                self.flush_segment(
                    &segment,
                    ctx.viewport_size,
                    ctx.device,
                    ctx.queue,
                    ctx.pipelines,
                    ctx.resources,
                    ctx.encoder,
                    target,
                    load,
                )?;
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_segment(segment.into_boxed());
                }
            }
            DrawItem::Backdrop(op) => self.replay_backdrop(
                &op,
                ctx.viewport_size,
                ctx.surface_format,
                ctx.device,
                ctx.queue,
                ctx.pipelines,
                ctx.resources,
                ctx.encoder,
                target,
            )?,
            DrawItem::OpacityLayer(layer) => self.flush_opacity_layer(
                layer,
                ctx.viewport_size,
                ctx.surface_format,
                ctx.device,
                ctx.queue,
                ctx.pipelines,
                ctx.resources,
                ctx.encoder,
                target,
                run.pool.as_deref_mut(),
            )?,
            DrawItem::AdvancedShape(op) => {
                if let Some(backdrop) = target.texture {
                    self.flush_advanced_shape(
                        &op,
                        backdrop,
                        target.view,
                        ctx.viewport_size,
                        ctx.surface_format,
                        ctx.device,
                        ctx.queue,
                        ctx.pipelines,
                        ctx.resources,
                        ctx.encoder,
                    )?;
                    tracing::trace!(
                        mode = ?op.mode,
                        bounds = ?op.device_bounds,
                        "GpuReplay: advanced shape blended onto its target"
                    );
                } else {
                    // Every pool and frame-graph texture is sampleable, so
                    // only a caller's view-only window target lands here.
                    tracing::warn!(
                        mode = ?op.mode,
                        "an advanced shape blend reached a target it cannot read; \
                         drawn as SrcOver"
                    );
                    self.flush_segment(
                        &op.segment,
                        ctx.viewport_size,
                        ctx.device,
                        ctx.queue,
                        ctx.pipelines,
                        ctx.resources,
                        ctx.encoder,
                        target,
                        wgpu::LoadOp::Load,
                    )?;
                }
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_segment(op.segment.into_boxed());
                }
            }
            DrawItem::SsaaPath(op) => {
                self.render_ssaa_path(
                    &op,
                    ctx.viewport_size,
                    ctx.surface_format,
                    ctx.device,
                    ctx.queue,
                    ctx.pipelines,
                    ctx.resources,
                    ctx.encoder,
                    target.view,
                    target.texture,
                )?;
                tracing::trace!(
                    mode = ?op.blend,
                    bounds = ?op.device_bounds,
                    "GpuReplay: SSAA path tile composited"
                );
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_ssaa_buffers(op.vertices, op.indices);
                }
            }
            DrawItem::PathShadow(op) => {
                self.render_path_shadow(&op, ctx, target)?;
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_ssaa_buffers(op.vertices, op.indices);
                }
            }
            DrawItem::ShaderFill(op) => self.replay_shader_fill(&op, ctx, target)?,
            DrawItem::Spatial(mut op) => {
                let prepared = run
                    .ahead
                    .as_deref_mut()
                    .and_then(|ahead| ahead.take_prepared(index));
                self.replay_spatial(&mut op, prepared, run.pool.as_deref_mut(), ctx, target)?;
            }
            DrawItem::Filter(mut op) => self.replay_filter(
                &mut op,
                ctx.viewport_size,
                ctx.surface_format,
                ctx.device,
                ctx.queue,
                ctx.pipelines,
                ctx.resources,
                ctx.encoder,
                target,
                run.pool.as_deref_mut(),
            )?,
        }
        Ok(())
    }
}

/// The debug group an item replays under, named for the pass kind it encodes
/// and, for a layer or an advanced shape, the blend it composites with.
#[derive(Clone, Copy, Debug)]
enum ItemGroup {
    Segment,
    Backdrop,
    Layer(BlendMode),
    AdvancedBlend(BlendMode),
    SsaaPath,
    PathShadow,
    ShaderFill,
    Scene3d,
    Filter,
}

impl ItemGroup {
    fn of(item: &DrawItem) -> Self {
        match item {
            DrawItem::Segment(_) => Self::Segment,
            DrawItem::Backdrop(_) => Self::Backdrop,
            DrawItem::OpacityLayer(layer) => Self::Layer(layer.blend),
            DrawItem::AdvancedShape(op) => Self::AdvancedBlend(op.mode),
            DrawItem::SsaaPath(_) => Self::SsaaPath,
            DrawItem::PathShadow(_) => Self::PathShadow,
            DrawItem::ShaderFill(_) => Self::ShaderFill,
            DrawItem::Spatial(_) => Self::Scene3d,
            DrawItem::Filter(_) => Self::Filter,
        }
    }
}

impl std::fmt::Display for ItemGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Segment => f.write_str("FLUI Segment"),
            Self::Backdrop => f.write_str("FLUI Backdrop"),
            Self::Layer(blend) => write!(f, "FLUI Layer {blend:?}"),
            Self::AdvancedBlend(blend) => write!(f, "FLUI Advanced Blend {blend:?}"),
            Self::SsaaPath => f.write_str("FLUI SSAA Path"),
            Self::PathShadow => f.write_str("FLUI Path Shadow"),
            Self::ShaderFill => f.write_str("FLUI Shader Fill"),
            Self::Scene3d => f.write_str("FLUI 3D Scene"),
            Self::Filter => f.write_str("FLUI Filter"),
        }
    }
}

/// Whether the first pass of a run is a segment's, which then takes the run's
/// clear instead of a clear pass of its own: the first item is a segment, or
/// there is no item and the tail holds draws.
fn first_pass_is_a_segment(items: &[DrawItem], tail: Option<&DrawSegment>) -> bool {
    match items.first() {
        Some(DrawItem::Segment(_)) => true,
        Some(_) => false,
        None => tail.is_some_and(|segment| !segment.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::first_pass_is_a_segment;
    use crate::record::command_ir::{DrawItem, DrawSegment};

    #[test]
    fn a_runs_clear_folds_into_its_first_segment() {
        assert!(
            !first_pass_is_a_segment(&[], None),
            "a run with nothing to draw clears in a pass of its own"
        );
        let empty = DrawSegment::new();
        assert!(
            !first_pass_is_a_segment(&[], Some(&empty)),
            "a run whose tail holds no draws clears in a pass of its own"
        );
        let mut tail = DrawSegment::new();
        tail.vertices.push(
            &mut tail.budget,
            crate::record::vertex::Vertex {
                position: [0.0, 0.0],
                color: [1.0, 0.0, 0.0, 1.0],
                tex_coord: [0.0, 0.0],
            },
        );
        assert!(
            first_pass_is_a_segment(&[], Some(&tail)),
            "a run whose only draws are its tail folds the clear into the tail"
        );
        assert!(
            first_pass_is_a_segment(&[DrawItem::Segment(DrawSegment::new().seal())], None),
            "a run that opens with a segment folds the clear into it"
        );
    }
}
