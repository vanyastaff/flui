//! Declarative `RenderGraph` DAG for offscreen passes (ADR-0429, ADR-0414).
//!
//! Keeps passes in declaration order (RAW and WAW edges only point forward),
//! culls dead passes, rejects reads of unwritten transient textures, synthesizes
//! `StoreOp::Discard` for transient TBDR attachments after their final touch,
//! and aliases non-overlapping transient textures onto shared physical
//! [`crate::resources::texture_pool::PooledTexture`] slots. [`FrameGraph`]
//! lowers a frame's 2D offscreen stages onto one such graph.

pub(crate) mod compile;
pub(crate) mod frame;
pub(crate) mod node;
pub(crate) mod transient;

#[cfg(test)]
use compile::CompileError;
pub(crate) use compile::{CompiledPass, Schedule};
pub(crate) use frame::{FrameGraph, PassTarget};
pub(crate) use node::{
    ColorWriteDecl, DepthWriteDecl, PassId, PassKind, PassNode, TextureBacking, TextureHandle,
    TextureNode, TransientTextureDesc,
};
pub(crate) use transient::TransientBindings;

use smallvec::SmallVec;

/// Reusable per-frame declarative render graph.
///
/// Calling [`Self::reset`] between frames retains all internal `Vec` capacities,
/// so building and compiling a frame's pass DAG performs zero heap allocations
/// once warmed.
#[derive(Default, Debug)]
pub(crate) struct RenderGraph {
    textures: Vec<TextureNode>,
    passes: Vec<PassNode>,
    scratch: compile::CompileScratch,
    schedule: Schedule,
}

impl RenderGraph {
    /// Create an empty reusable render graph.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Clear nodes from the previous frame while preserving allocated capacity.
    pub(crate) fn reset(&mut self) {
        self.textures.clear();
        self.passes.clear();
        self.schedule.clear();
    }

    /// Import an external texture (swapchain view, retained target, or slot texture).
    pub(crate) fn import_texture(&mut self, label: &'static str, exported: bool) -> TextureHandle {
        let id = TextureHandle(self.textures.len() as u32);
        self.textures.push(TextureNode {
            label,
            kind: TextureBacking::Imported { exported },
        });
        id
    }

    /// Declare a frame-transient virtual attachment eligible for aliasing and `Discard`.
    pub(crate) fn create_transient(
        &mut self,
        label: &'static str,
        desc: TransientTextureDesc,
    ) -> TextureHandle {
        let id = TextureHandle(self.textures.len() as u32);
        self.textures.push(TextureNode {
            label,
            kind: TextureBacking::Transient(desc),
        });
        id
    }

    /// Add a pass to the graph using [`PassBuilder`].
    pub(crate) fn add_pass(
        &mut self,
        label: &'static str,
        kind: PassKind,
        build: impl FnOnce(&mut PassBuilder<'_>),
    ) -> PassId {
        let id = PassId(self.passes.len() as u32);
        let mut node = PassNode {
            label,
            kind,
            reads: SmallVec::new(),
            color_writes: SmallVec::new(),
            depth_write: None,
        };
        let mut builder = PassBuilder { node: &mut node };
        build(&mut builder);
        self.passes.push(node);
        id
    }

    /// Compile the recorded DAG into a culled schedule in declaration order.
    pub(crate) fn compile(&mut self) -> Result<&Schedule, compile::CompileError> {
        compile::compile_graph(
            &self.textures,
            &self.passes,
            &mut self.scratch,
            &mut self.schedule,
        )?;
        Ok(&self.schedule)
    }

    /// Number of passes declared since the last [`Self::reset`].
    pub(crate) fn pass_count(&self) -> usize {
        self.passes.len()
    }

    /// The declared pass `id`, for tests that compare its reads against the
    /// compiled schedule.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pass(&self, id: PassId) -> &PassNode {
        &self.passes[id.0 as usize]
    }

    /// Borrow the virtual texture table and compiled schedule simultaneously.
    pub(crate) fn textures_and_schedule(&self) -> (&[TextureNode], &Schedule) {
        (&self.textures, &self.schedule)
    }
}

/// Scoped pass declaration builder passed to [`RenderGraph::add_pass`].
pub(crate) struct PassBuilder<'a> {
    node: &'a mut PassNode,
}

impl PassBuilder<'_> {
    /// Declare that this pass samples or copies from `texture`.
    pub(crate) fn read(&mut self, texture: TextureHandle) -> &mut Self {
        if !self.node.reads.contains(&texture) {
            self.node.reads.push(texture);
        }
        self
    }

    /// Declare a color attachment write on `target`.
    pub(crate) fn write_color(
        &mut self,
        target: TextureHandle,
        clear_color: Option<wgpu::Color>,
    ) -> &mut Self {
        self.node.color_writes.push(ColorWriteDecl {
            target,
            clear_color,
            resolve_target: None,
        });
        self
    }

    /// Declare an MSAA color attachment write on `msaa_target` resolving into `resolve_target`.
    pub(crate) fn write_msaa_color(
        &mut self,
        msaa_target: TextureHandle,
        resolve_target: TextureHandle,
        clear_color: Option<wgpu::Color>,
    ) -> &mut Self {
        self.node.color_writes.push(ColorWriteDecl {
            target: msaa_target,
            clear_color,
            resolve_target: Some(resolve_target),
        });
        self
    }

    /// Declare a depth attachment write on `target`.
    pub(crate) fn write_depth(
        &mut self,
        target: TextureHandle,
        clear_depth: Option<f32>,
    ) -> &mut Self {
        self.node.depth_write = Some(DepthWriteDecl {
            target,
            clear_depth,
        });
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "testing")]
    use crate::resources::texture_pool::TexturePool;

    const TRANSIENT_256: TransientTextureDesc = TransientTextureDesc {
        width: 256,
        height: 256,
        format: wgpu::TextureFormat::Rgba8Unorm,
        sample_count: 1,
    };

    #[test]
    fn culls_unread_transient_writes() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let unused = graph.create_transient("dead_offscreen", TRANSIENT_256);
        let dead_chain_src = graph.create_transient("dead_chain_src", TRANSIENT_256);
        let dead_chain_dst = graph.create_transient("dead_chain_dst", TRANSIENT_256);
        let dead_snapshot = graph.create_transient("dead_snapshot", TRANSIENT_256);
        let live_stage = graph.create_transient("live_stage", TRANSIENT_256);

        let bg = graph.add_pass("background", PassKind::Render2d, |b| {
            b.write_color(surface, Some(wgpu::Color::BLACK));
        });
        let _dead_single = graph.add_pass("dead_blur", PassKind::Filter, |b| {
            b.write_color(unused, Some(wgpu::Color::TRANSPARENT));
        });
        let _dead_first = graph.add_pass("dead_chain_0", PassKind::Render2d, |b| {
            b.write_color(dead_chain_src, Some(wgpu::Color::TRANSPARENT));
        });
        let _dead_second = graph.add_pass("dead_chain_1", PassKind::Filter, |b| {
            b.read(dead_chain_src).write_color(dead_chain_dst, None);
        });
        // Reading a live attachment into an unread transient (like an unused
        // backdrop group snapshot) must still be culled even when a later pass
        // writes the attachment.
        let _dead_copy = graph.add_pass("dead_backdrop_snapshot", PassKind::Copy, |b| {
            b.read(surface).write_color(dead_snapshot, None);
        });
        let live_produce = graph.add_pass("live_produce", PassKind::Render2d, |b| {
            b.write_color(live_stage, Some(wgpu::Color::TRANSPARENT));
        });
        let live_composite = graph.add_pass("live_composite", PassKind::Composite, |b| {
            b.read(live_stage).write_color(surface, None);
        });

        let schedule = graph.compile().expect("valid DAG");
        let scheduled_ids: Vec<PassId> = schedule.passes.iter().map(|p| p.id).collect();
        assert_eq!(scheduled_ids, vec![bg, live_produce, live_composite]);
        assert_eq!(
            schedule.passes[0].color_attachments[0].load,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        );
        assert_eq!(
            schedule.passes[0].color_attachments[0].store,
            wgpu::StoreOp::Store
        );
        assert_eq!(
            schedule.passes[2].color_attachments[0].load,
            wgpu::LoadOp::Load
        );
        assert_eq!(
            schedule.transients.len(),
            1,
            "unread transient writes must produce no liveness interval: {:?}",
            schedule.transients
        );
        assert_eq!(schedule.transients[0].texture, live_stage);

        #[cfg(feature = "testing")]
        {
            let device = crate::tests::support::noop_device();
            let mut pool = TexturePool::with_capacity(device, 8);
            let mut bindings = TransientBindings::default();
            bindings.materialize(&graph.textures, &graph.schedule, &mut pool);
            assert_eq!(bindings.physical_count(), 1);
            assert!(bindings.get(unused).is_none());
            assert!(bindings.get(dead_chain_src).is_none());
            assert!(bindings.get(dead_chain_dst).is_none());
            assert!(bindings.get(dead_snapshot).is_none());
            assert!(bindings.get(live_stage).is_some());
            bindings.release(&mut pool);
        }
    }

    #[test]
    fn rejects_transient_read_without_preceding_writer() {
        // 1. Transient texture that no pass ever writes.
        let mut unwritten_graph = RenderGraph::new();
        let surface = unwritten_graph.import_texture("surface", true);
        let stale = unwritten_graph.create_transient("unwritten_transient", TRANSIENT_256);
        unwritten_graph.add_pass("sample_unwritten", PassKind::Composite, |b| {
            b.read(stale).write_color(surface, None);
        });
        assert_eq!(
            unwritten_graph.compile(),
            Err(CompileError::UnwrittenTransient(stale))
        );
        assert_eq!(unwritten_graph.schedule, Schedule::default());

        #[cfg(feature = "testing")]
        {
            let device = crate::tests::support::noop_device();
            let mut pool = TexturePool::with_capacity(device, 8);
            let mut bindings = TransientBindings::default();
            bindings.materialize(
                &unwritten_graph.textures,
                &unwritten_graph.schedule,
                &mut pool,
            );
            assert_eq!(bindings.physical_count(), 0);
            assert!(bindings.get(stale).is_none());
        }

        // 2. Transient texture read before its first writer in declaration order.
        let mut late_writer_graph = RenderGraph::new();
        let surface = late_writer_graph.import_texture("surface", true);
        let late = late_writer_graph.create_transient("late_transient", TRANSIENT_256);
        late_writer_graph.add_pass("read_before_write", PassKind::Composite, |b| {
            b.read(late).write_color(surface, None);
        });
        late_writer_graph.add_pass("write_too_late", PassKind::Render2d, |b| {
            b.write_color(late, Some(wgpu::Color::TRANSPARENT));
        });
        assert_eq!(
            late_writer_graph.compile(),
            Err(CompileError::UnwrittenTransient(late))
        );
    }

    #[test]
    fn rejects_invalid_texture_handles() {
        let bogus = TextureHandle(7);

        let mut bad_read = RenderGraph::new();
        let s = bad_read.import_texture("surface", true);
        bad_read.add_pass("bad_read", PassKind::Composite, |b| {
            b.read(bogus).write_color(s, None);
        });
        assert_eq!(bad_read.compile(), Err(CompileError::InvalidTexture(bogus)));

        let mut bad_color = RenderGraph::new();
        bad_color.add_pass("bad_color", PassKind::Render2d, |b| {
            b.write_color(bogus, None);
        });
        assert_eq!(
            bad_color.compile(),
            Err(CompileError::InvalidTexture(bogus))
        );

        let mut bad_resolve = RenderGraph::new();
        let msaa = bad_resolve.create_transient(
            "msaa",
            TransientTextureDesc {
                sample_count: 4,
                ..TRANSIENT_256
            },
        );
        bad_resolve.add_pass("bad_resolve", PassKind::Render3d, |b| {
            b.write_msaa_color(msaa, bogus, None);
        });
        assert_eq!(
            bad_resolve.compile(),
            Err(CompileError::InvalidTexture(bogus))
        );

        let mut bad_depth = RenderGraph::new();
        bad_depth.add_pass("bad_depth", PassKind::Render3d, |b| {
            b.write_depth(bogus, Some(1.0));
        });
        assert_eq!(
            bad_depth.compile(),
            Err(CompileError::InvalidTexture(bogus))
        );
    }

    #[test]
    fn preserves_declaration_order_across_destination_reads_and_writes() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let snapshot = graph.create_transient(
            "backdrop_snapshot",
            TransientTextureDesc {
                width: 128,
                height: 128,
                format: wgpu::TextureFormat::Rgba8Unorm,
                sample_count: 1,
            },
        );

        let clear = graph.add_pass("frame_clear", PassKind::Render2d, |b| {
            b.write_color(surface, Some(wgpu::Color::WHITE));
        });
        let copy = graph.add_pass("backdrop_copy", PassKind::Copy, |b| {
            b.read(surface).write_color(snapshot, None);
        });
        let composite = graph.add_pass("backdrop_composite", PassKind::Composite, |b| {
            b.read(snapshot).write_color(surface, None);
        });

        let schedule = graph.compile().expect("valid DAG");
        assert_eq!(schedule.passes.len(), 3);
        assert_eq!(schedule.passes[0].id, clear);
        assert_eq!(schedule.passes[1].id, copy);
        assert_eq!(schedule.passes[2].id, composite);
        assert_eq!(
            schedule.passes[1].color_attachments[0].load,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            "first write to transient without explicit clear color clears to transparent"
        );
    }

    #[test]
    fn keeps_declaration_order_between_reader_and_later_overwriter() {
        let mut graph = RenderGraph::new();
        let imported_src = graph.import_texture("imported_src", false);
        let surface = graph.import_texture("surface", true);
        let copy_buf = graph.create_transient(
            "copy_buf",
            TransientTextureDesc {
                width: 64,
                height: 64,
                format: wgpu::TextureFormat::Rgba8Unorm,
                sample_count: 1,
            },
        );

        let reader = graph.add_pass("read_imported_before_overwrite", PassKind::Filter, |b| {
            b.read(imported_src).write_color(copy_buf, None);
        });
        let overwriter = graph.add_pass("overwrite_imported", PassKind::Render2d, |b| {
            b.write_color(imported_src, Some(wgpu::Color::RED));
        });
        let combine = graph.add_pass("combine_both", PassKind::Composite, |b| {
            b.read(imported_src)
                .read(copy_buf)
                .write_color(surface, Some(wgpu::Color::BLACK));
        });

        let schedule = graph.compile().expect("declaration-order DAG compiles");
        let order: Vec<PassId> = schedule.passes.iter().map(|p| p.id).collect();
        let reader_pos = order.iter().position(|&id| id == reader).unwrap();
        let writer_pos = order.iter().position(|&id| id == overwriter).unwrap();
        let combine_pos = order.iter().position(|&id| id == combine).unwrap();
        assert!(
            reader_pos < writer_pos && writer_pos < combine_pos,
            "declaration order must keep reader ({reader_pos}) before overwriter ({writer_pos}): {order:?}"
        );
    }

    #[test]
    fn synthesizes_tbdr_discard_and_aliases_disjoint_transients() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let desc = TransientTextureDesc {
            width: 512,
            height: 512,
            format: wgpu::TextureFormat::Rgba8Unorm,
            sample_count: 1,
        };
        let depth_desc = TransientTextureDesc {
            width: 512,
            height: 512,
            format: wgpu::TextureFormat::Depth32Float,
            sample_count: 1,
        };

        let msaa_desc = TransientTextureDesc {
            sample_count: 4,
            ..desc
        };
        let t0 = graph.create_transient("filter_stage_0", desc);
        let t1 = graph.create_transient("filter_stage_1", desc);
        let t2 = graph.create_transient("filter_stage_2", desc);
        let t3 = graph.create_transient("filter_stage_3", desc);
        let depth = graph.create_transient("scene_3d_depth", depth_desc);
        let msaa = graph.create_transient("scene_3d_msaa", msaa_desc);

        graph.add_pass("scene_3d", PassKind::Render3d, |b| {
            b.write_msaa_color(msaa, t0, Some(wgpu::Color::TRANSPARENT))
                .write_depth(depth, Some(1.0));
        });
        graph.add_pass("blur_h1", PassKind::Filter, |b| {
            b.read(t0).write_color(t1, None);
        });
        graph.add_pass("blur_v1", PassKind::Filter, |b| {
            b.read(t1).write_color(t2, None);
        });
        graph.add_pass("color_matrix", PassKind::Filter, |b| {
            b.read(t2).write_color(t3, None);
        });
        graph.add_pass("composite_to_2d", PassKind::Composite, |b| {
            b.read(t3).write_color(surface, Some(wgpu::Color::BLACK));
        });

        let schedule = graph.compile().expect("valid DAG");
        assert_eq!(schedule.passes.len(), 5);

        let depth_att = schedule.passes[0]
            .depth_attachment
            .expect("depth attachment present");
        assert_eq!(depth_att.store, wgpu::StoreOp::Discard);
        let msaa_att = schedule.passes[0].color_attachments[0];
        assert_eq!(msaa_att.target, msaa);
        assert_eq!(
            msaa_att.store,
            wgpu::StoreOp::Discard,
            "an MSAA target resolved in its pass is not written back"
        );

        let color_slots: std::collections::BTreeSet<usize> = schedule
            .transients
            .iter()
            .filter(|i| i.texture != depth && i.texture != msaa)
            .map(|i| i.physical_slot)
            .collect();
        assert_eq!(
            color_slots.len(),
            2,
            "4-stage filter chain must alias into 2 physical textures, got {:?}",
            schedule.transients
        );
    }

    #[test]
    fn detects_dependency_cycle() {
        let mut graph = RenderGraph::new();
        let a = graph.import_texture("a", true);
        graph.add_pass("self_loop", PassKind::Filter, |b| {
            b.read(a).write_color(a, None);
        });
        assert_eq!(graph.compile(), Err(CompileError::CycleDetected));

        let mut resolve_loop = RenderGraph::new();
        let out = resolve_loop.import_texture("out", true);
        let msaa = resolve_loop.create_transient(
            "msaa",
            TransientTextureDesc {
                sample_count: 4,
                ..TRANSIENT_256
            },
        );
        resolve_loop.add_pass("resolve_loop", PassKind::Render3d, |b| {
            b.read(out).write_msaa_color(msaa, out, None);
        });
        assert_eq!(resolve_loop.compile(), Err(CompileError::CycleDetected));

        let mut depth_loop = RenderGraph::new();
        let depth = depth_loop.import_texture("depth", true);
        depth_loop.add_pass("depth_loop", PassKind::Render3d, |b| {
            b.read(depth).write_depth(depth, None);
        });
        assert_eq!(depth_loop.compile(), Err(CompileError::CycleDetected));
    }

    #[cfg(feature = "testing")]
    #[test]
    fn transient_bindings_materialize_only_aliased_pool_textures() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 16);

        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let desc = TransientTextureDesc {
            width: 256,
            height: 256,
            format: wgpu::TextureFormat::Rgba8Unorm,
            sample_count: 1,
        };
        let a = graph.create_transient("a", desc);
        let b = graph.create_transient("b", desc);
        let c = graph.create_transient("c", desc);
        graph.add_pass("p0", PassKind::Render2d, |p| {
            p.write_color(a, Some(wgpu::Color::TRANSPARENT));
        });
        graph.add_pass("p1", PassKind::Filter, |p| {
            p.read(a).write_color(b, None);
        });
        graph.add_pass("p2", PassKind::Filter, |p| {
            p.read(b).write_color(c, None);
        });
        graph.add_pass("p3", PassKind::Composite, |p| {
            p.read(c).write_color(surface, Some(wgpu::Color::BLACK));
        });

        let _ = graph.compile().expect("compiles");
        let mut bindings = TransientBindings::default();
        bindings.materialize(&graph.textures, &graph.schedule, &mut pool);
        assert_eq!(bindings.physical_count(), 2);
        bindings.release(&mut pool);
    }

    #[test]
    fn msaa_resolve_initializes_transient_target_for_later_load() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let resolved = graph.create_transient(
            "resolved_offscreen",
            TransientTextureDesc {
                width: 64,
                height: 64,
                format: wgpu::TextureFormat::Rgba8Unorm,
                sample_count: 1,
            },
        );
        let msaa = graph.create_transient(
            "msaa",
            TransientTextureDesc {
                width: 64,
                height: 64,
                format: wgpu::TextureFormat::Rgba8Unorm,
                sample_count: 4,
            },
        );

        graph.add_pass("msaa_draw", PassKind::Render3d, |p| {
            p.write_msaa_color(msaa, resolved, Some(wgpu::Color::TRANSPARENT));
        });
        graph.add_pass("overlay", PassKind::Render2d, |p| {
            p.write_color(resolved, None);
        });
        graph.add_pass("present", PassKind::Composite, |p| {
            p.read(resolved).write_color(surface, None);
        });

        let schedule = graph.compile().expect("compiles");
        let overlay = schedule
            .passes
            .iter()
            .find(|p| p.label == "overlay")
            .expect("overlay pass present");
        assert_eq!(
            overlay.color_attachments[0].load,
            wgpu::LoadOp::Load,
            "overlay pass must load MSAA-resolved transient pixels, not clear them"
        );
        assert_eq!(overlay.color_attachments[0].store, wgpu::StoreOp::Store);
    }

    #[test]
    fn depth_attachment_loads_after_first_pass_and_discards_on_last_touch() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let depth = graph.create_transient(
            "depth",
            TransientTextureDesc {
                width: 64,
                height: 64,
                format: wgpu::TextureFormat::Depth32Float,
                sample_count: 1,
            },
        );

        graph.add_pass("opaque", PassKind::Render3d, |p| {
            p.write_color(surface, Some(wgpu::Color::BLACK))
                .write_depth(depth, None);
        });
        graph.add_pass("translucent", PassKind::Render3d, |p| {
            p.write_color(surface, None).write_depth(depth, None);
        });

        let schedule = graph.compile().expect("compiles");
        let d0 = schedule.passes[0].depth_attachment.expect("opaque depth");
        assert_eq!(d0.load, wgpu::LoadOp::Clear(1.0));
        assert_eq!(d0.store, wgpu::StoreOp::Store);
        let d1 = schedule.passes[1]
            .depth_attachment
            .expect("translucent depth");
        assert_eq!(d1.load, wgpu::LoadOp::Load);
        assert_eq!(d1.store, wgpu::StoreOp::Discard);
    }

    #[test]
    fn msaa_attachment_loaded_later_is_stored_not_discarded() {
        let mut graph = RenderGraph::new();
        let target = graph.import_texture("target", true);
        let msaa_desc = TransientTextureDesc {
            width: 64,
            height: 64,
            format: wgpu::TextureFormat::Rgba8Unorm,
            sample_count: 4,
        };
        let msaa = graph.create_transient("msaa", msaa_desc);

        graph.add_pass("p1", PassKind::Render3d, |p| {
            p.write_msaa_color(msaa, target, Some(wgpu::Color::TRANSPARENT));
        });
        graph.add_pass("p2", PassKind::Render3d, |p| {
            p.write_msaa_color(msaa, target, None);
        });

        let schedule = graph.compile().expect("compiles");
        let p1 = schedule
            .passes
            .iter()
            .find(|p| p.label == "p1")
            .expect("p1 present");
        assert!(
            matches!(p1.color_attachments[0].store, wgpu::StoreOp::Store),
            "msaa attachment loaded by p2 must not be discarded by p1"
        );
    }
}
